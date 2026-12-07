//! Backup and restore: everything rustdeck keeps (settings, profiles, the
//! images they use, and optionally token hashes) in one zip file.
//!
//! Layout inside the zip:
//!
//! ```text
//! manifest.json         what's inside, format version
//! settings.toml
//! profiles/<name>.toml  as written on disk (comments kept)
//! assets/<sha256>.<ext> only the images some profile (or look) uses
//! looks/<name>.toml     the look library files (an export: the ones its profile names)
//! tokens.json           optional: token *hashes* and scopes, never plaintext
//! ```
//!
//! A **profile export** is the same format holding one profile and its
//! images, no settings or tokens, with `single_profile` set in the manifest;
//! it's imported (added beside the others), never restored over everything.
//!
//! Reading is strict, because a backup is a file from anywhere: only those
//! names are accepted (nothing can land outside the config dirs), sizes are
//! capped while reading (not trusted from headers), every profile, the
//! settings and the token file must parse, and every asset must hash to its
//! own name.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

use sd_proto::ipc::DaemonSettings;
use sd_proto::{AssetId, Profile, ProfileName};
use serde::{Deserialize, Serialize};

use crate::assets::{self, MAX_ASSET_BYTES};
use crate::atomic::{write_atomic, write_atomic_private};
use crate::{profiles, settings, tokens, AssetStore, ConfigError, Paths, ProfileStore, Result};

/// Bumped if the layout changes incompatibly.
/// 2: adds `looks/`.
pub const FORMAT: u32 = 2;
const MAX_ENTRIES: usize = 10_000;
/// Text files (manifest, settings, profiles, tokens).
const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;
/// All entries together, uncompressed.
const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub app: String,
    /// rustdeck version that wrote it.
    pub version: String,
    pub created_unix: u64,
    pub profiles: Vec<ProfileName>,
    pub assets: usize,
    pub tokens: bool,
    /// Images a profile refers to that weren't in the asset store.
    #[serde(default)]
    pub missing_assets: Vec<AssetId>,
    /// A one-profile export (see the module docs), not a full backup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single_profile: bool,
}

/// A backup, read and fully validated, ready to restore.
#[derive(Debug)]
pub struct Backup {
    pub manifest: Manifest,
    settings_text: Option<String>,
    pub settings: Option<DaemonSettings>,
    profiles: Vec<(Profile, String)>,
    assets: Vec<(AssetId, Vec<u8>)>,
    tokens: Option<Vec<u8>>,
    /// Look library files, by name, as written.
    looks: Vec<(String, String)>,
}

impl Backup {
    pub fn profiles(&self) -> impl Iterator<Item = &Profile> {
        self.profiles.iter().map(|(p, _)| p)
    }

    pub fn asset_count(&self) -> usize {
        self.assets.len()
    }

    pub fn has_tokens(&self) -> bool {
        self.tokens.is_some()
    }

    /// The images in the file (each already checked against its name).
    /// The look files, by name, as written.
    pub fn looks(&self) -> &[(String, String)] {
        &self.looks
    }

    pub fn assets(&self) -> &[(AssetId, Vec<u8>)] {
        &self.assets
    }
}

fn invalid(m: impl Into<String>) -> ConfigError {
    ConfigError::Invalid(m.into())
}

fn zip_err(e: zip::result::ZipError) -> ConfigError {
    ConfigError::Invalid(format!("not a readable zip: {e}"))
}

/// Write a backup of everything under `paths` to `out`. The file appears
/// complete or not at all (written aside, then renamed).
pub fn write(paths: &Paths, out: &Path, include_tokens: bool, version: &str) -> Result<Manifest> {
    write_with(paths, out, None, include_tokens, version)
}

/// Write profile `name` and the images it uses to `out` (a profile export).
pub fn write_profile(
    paths: &Paths,
    name: &ProfileName,
    out: &Path,
    version: &str,
) -> Result<Manifest> {
    write_with(paths, out, Some(name), false, version)
}

fn write_with(
    paths: &Paths,
    out: &Path,
    only: Option<&ProfileName>,
    include_tokens: bool,
    version: &str,
) -> Result<Manifest> {
    let store = ProfileStore::new(paths.profiles_dir());
    let asset_store = AssetStore::new(paths.assets_dir());
    let mut profile_files = Vec::new();
    let mut wanted: BTreeMap<String, AssetId> = BTreeMap::new();
    let mut looks_wanted = std::collections::BTreeSet::new();
    // A live tile left on "Automatic" uses its source's default look, which
    // may be a customised file (an export carries no settings to say so).
    let source_defaults: BTreeMap<String, &'static str> = match only {
        Some(_) => settings::load(&paths.settings_file())
            .map(|s| {
                s.sources
                    .iter()
                    .filter_map(|src| {
                        Some((src.tile.as_str().to_string(), src.kind.default_look()?))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        None => BTreeMap::new(),
    };
    let names = match only {
        Some(n) => {
            if !store.list()?.contains(n) {
                return Err(ConfigError::NotFound(format!("profile {n}")));
            }
            vec![n.clone()]
        }
        None => store.list()?,
    };
    for name in names {
        let path = paths.profiles_dir().join(format!("{name}.toml"));
        let text = std::fs::read_to_string(&path)?;
        let p = profiles::parse(&text)
            .map_err(|e| invalid(format!("profile {name} won't load, fix it first: {e}")))?;
        for id in p.asset_ids() {
            wanted.insert(id.as_str().to_string(), id);
        }
        looks_wanted.extend(p.look_names());
        for t in &p.tiles {
            if let sd_proto::Content::Live { id, look: None, .. } = &t.content {
                if let Some(d) = source_defaults.get(id.as_str()) {
                    looks_wanted.insert(d.to_string());
                }
            }
        }
        profile_files.push((name, text));
    }
    // Look files: all of them for a backup; for an export, the ones its
    // profile names (built-ins need no file).
    let mut look_files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(paths.looks_dir()) {
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let Some(name) = path
                .extension()
                .filter(|e| *e == "toml")
                .and_then(|_| path.file_stem())
                .and_then(|n| n.to_str())
                .map(String::from)
            else {
                continue;
            };
            if only.is_some() && !looks_wanted.contains(&name) {
                continue;
            }
            let text = std::fs::read_to_string(&path)?;
            // A look that doesn't load is left out, like the daemon skips it.
            let Ok(look) = toml::from_str::<sd_proto::Look>(&text) else {
                continue;
            };
            if look.validate().is_err() || sd_proto::look::check_library_name(&name).is_err() {
                continue;
            }
            for id in look.assets() {
                wanted.insert(id.as_str().to_string(), id.clone());
            }
            look_files.push((name, text));
        }
    }
    let mut asset_files = Vec::new();
    let mut missing = Vec::new();
    for id in wanted.into_values() {
        match asset_store.get(&id) {
            Ok(b) => asset_files.push((id, b)),
            Err(ConfigError::NotFound(_)) => missing.push(id),
            Err(e) => return Err(e),
        }
    }
    let settings_text = match std::fs::read_to_string(paths.settings_file()) {
        Ok(_) if only.is_some() => None,
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let tokens = if include_tokens {
        match std::fs::read(paths.tokens_file()) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        }
    } else {
        None
    };
    let manifest = Manifest {
        format: FORMAT,
        app: "rustdeck".into(),
        version: version.into(),
        created_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        profiles: profile_files.iter().map(|(n, _)| n.clone()).collect(),
        assets: asset_files.len(),
        tokens: tokens.is_some(),
        missing_assets: missing,
        single_profile: only.is_some(),
    };

    let partial = out.with_extension("zip.partial");
    let result = (|| -> Result<()> {
        let file = std::fs::File::create(&partial)?;
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o600);
        let mut put = |name: &str, bytes: &[u8]| -> Result<()> {
            zip.start_file(name, opts).map_err(zip_err)?;
            zip.write_all(bytes)?;
            Ok(())
        };
        let manifest_json =
            serde_json::to_vec_pretty(&manifest).map_err(|e| ConfigError::Parse(e.to_string()))?;
        put("manifest.json", &manifest_json)?;
        if let Some(t) = &settings_text {
            put("settings.toml", t.as_bytes())?;
        }
        for (name, text) in &profile_files {
            put(&format!("profiles/{name}.toml"), text.as_bytes())?;
        }
        for (id, bytes) in &asset_files {
            put(&format!("assets/{id}"), bytes)?;
        }
        for (name, text) in &look_files {
            put(&format!("looks/{name}.toml"), text.as_bytes())?;
        }
        if let Some(t) = &tokens {
            put("tokens.json", t)?;
        }
        zip.finish().map_err(zip_err)?.sync_all()?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            std::fs::rename(&partial, out)?;
            Ok(manifest)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

/// Read and validate a backup. Nothing is written.
pub fn read(path: &Path) -> Result<Backup> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(zip_err)?;
    if zip.len() > MAX_ENTRIES {
        return Err(invalid(format!(
            "{} entries (max {MAX_ENTRIES})",
            zip.len()
        )));
    }
    let mut total = 0u64;
    let mut manifest: Option<Manifest> = None;
    let mut settings_text = None;
    let mut profile_list: BTreeMap<String, (Profile, String)> = BTreeMap::new();
    let mut assets: BTreeMap<String, (AssetId, Vec<u8>)> = BTreeMap::new();
    let mut tokens = None;
    let mut looks: BTreeMap<String, String> = BTreeMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(zip_err)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(zip_err)?.into_owned();
        let kind = classify(&name)?;
        let cap = match kind {
            Entry::Asset(_) => MAX_ASSET_BYTES as u64,
            _ => MAX_TEXT_BYTES,
        };
        let mut bytes = Vec::new();
        (&mut entry).take(cap + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > cap {
            return Err(invalid(format!("{name}: larger than {cap} bytes")));
        }
        total += bytes.len() as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(invalid("backup is larger than 2 GiB unpacked"));
        }
        let text = |b: Vec<u8>| {
            String::from_utf8(b).map_err(|_| invalid(format!("{name}: not UTF-8 text")))
        };
        match kind {
            Entry::Manifest => {
                let m: Manifest = serde_json::from_slice(&bytes)
                    .map_err(|e| ConfigError::Parse(format!("manifest.json: {e}")))?;
                if m.app != "rustdeck" {
                    return Err(invalid("not a rustdeck backup"));
                }
                if m.format > FORMAT {
                    return Err(invalid(format!(
                        "backup format {} is newer than this rustdeck understands ({FORMAT}); upgrade first",
                        m.format
                    )));
                }
                manifest = Some(m);
            }
            Entry::Settings => {
                let t = text(bytes)?;
                settings::parse(&t)?;
                settings_text = Some(t);
            }
            Entry::Profile(n) => {
                let t = text(bytes)?;
                let p = profiles::parse(&t).map_err(|e| invalid(format!("{name}: {e}")))?;
                if p.name != n {
                    return Err(invalid(format!(
                        "{name}: names profile {:?}",
                        p.name.as_str()
                    )));
                }
                if profile_list.insert(n.as_str().into(), (p, t)).is_some() {
                    return Err(invalid(format!("{name} appears twice")));
                }
            }
            Entry::Asset(id) => {
                let actual = assets::id_for(&bytes)?;
                if actual != id {
                    return Err(invalid(format!(
                        "{name}: contents don't match its name (corrupted?)"
                    )));
                }
                if assets.insert(id.as_str().into(), (id, bytes)).is_some() {
                    return Err(invalid(format!("{name} appears twice")));
                }
            }
            Entry::Tokens => {
                tokens::validate_file(&bytes)?;
                tokens = Some(bytes);
            }
            Entry::Look(n) => {
                let t = text(bytes)?;
                let l: sd_proto::Look =
                    toml::from_str(&t).map_err(|e| invalid(format!("{name}: {e}")))?;
                l.validate().map_err(|e| invalid(format!("{name}: {e}")))?;
                if looks.insert(n, t).is_some() {
                    return Err(invalid(format!("{name} appears twice")));
                }
            }
        }
    }
    let manifest = manifest.ok_or_else(|| invalid("no manifest.json: not a rustdeck backup"))?;
    let profiles: Vec<(Profile, String)> = profile_list.into_values().collect();
    for (p, _) in &profiles {
        for id in p.asset_ids() {
            let known = assets.contains_key(id.as_str()) || manifest.missing_assets.contains(&id);
            if !known {
                return Err(invalid(format!(
                    "profile {} uses image {id}, which isn't in the backup",
                    p.name
                )));
            }
        }
    }
    for (n, t) in &looks {
        let l: sd_proto::Look = toml::from_str(t).map_err(|e| invalid(format!("{n}: {e}")))?;
        for id in l.assets() {
            if !assets.contains_key(id.as_str()) && !manifest.missing_assets.contains(id) {
                return Err(invalid(format!(
                    "look {n} uses image {id}, which isn't in the backup"
                )));
            }
        }
    }
    let settings = settings_text.as_deref().map(settings::parse).transpose()?;
    Ok(Backup {
        looks: looks.into_iter().collect(),
        manifest,
        settings_text,
        settings,
        profiles,
        assets: assets.into_values().collect(),
        tokens,
    })
}

enum Entry {
    Manifest,
    Settings,
    Profile(ProfileName),
    Asset(AssetId),
    Tokens,
    Look(String),
}

/// Map an entry name to what it is; anything else is refused.
fn classify(name: &str) -> Result<Entry> {
    let bad = || invalid(format!("unexpected file in backup: {name:?}"));
    Ok(match name {
        "manifest.json" => Entry::Manifest,
        "settings.toml" => Entry::Settings,
        "tokens.json" => Entry::Tokens,
        _ => {
            if let Some(stem) = name
                .strip_prefix("profiles/")
                .and_then(|r| r.strip_suffix(".toml"))
            {
                Entry::Profile(ProfileName::new(stem).map_err(|_| bad())?)
            } else if let Some(id) = name.strip_prefix("assets/") {
                Entry::Asset(AssetId::new(id).map_err(|_| bad())?)
            } else if let Some(stem) = name
                .strip_prefix("looks/")
                .and_then(|r| r.strip_suffix(".toml"))
            {
                sd_proto::look::check_library_name(stem).map_err(|_| bad())?;
                Entry::Look(stem.to_string())
            } else {
                return Err(bad());
            }
        }
    })
}

/// Replace what's under `paths` with the backup: assets are added, profiles
/// and settings replaced, profiles not in the backup deleted, and tokens
/// replaced if the backup has them. The caller (the daemon, the only writer)
/// reloads afterwards.
pub fn restore(paths: &Paths, b: &Backup) -> Result<()> {
    if b.manifest.single_profile {
        return Err(invalid(
            "this is a one-profile export, not a full backup: import it as a profile instead",
        ));
    }
    let asset_store = AssetStore::new(paths.assets_dir());
    for (id, bytes) in &b.assets {
        let stored = asset_store.put(bytes)?;
        debug_assert_eq!(&stored, id);
    }
    let store = ProfileStore::new(paths.profiles_dir());
    std::fs::create_dir_all(paths.profiles_dir())?;
    for (p, text) in &b.profiles {
        write_atomic(
            &paths.profiles_dir().join(format!("{}.toml", p.name)),
            text.as_bytes(),
        )?;
    }
    for name in store.list()? {
        if !b.profiles.iter().any(|(p, _)| p.name == name) {
            store.delete(&name)?;
        }
    }
    if let Some(t) = &b.settings_text {
        write_atomic(&paths.settings_file(), t.as_bytes())?;
    }
    // The look library is replaced too: files not in the backup go.
    std::fs::create_dir_all(paths.looks_dir())?;
    for (name, text) in &b.looks {
        write_atomic(
            &paths.looks_dir().join(format!("{name}.toml")),
            text.as_bytes(),
        )?;
    }
    if let Ok(entries) = std::fs::read_dir(paths.looks_dir()) {
        for path in entries.flatten().map(|e| e.path()) {
            let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or("");
            let is_look = path.extension().is_some_and(|e| e == "toml");
            if is_look && !b.looks.iter().any(|(n, _)| n == stem) {
                std::fs::remove_file(&path)?;
            }
        }
    }
    if let Some(t) = &b.tokens {
        write_atomic_private(&paths.tokens_file(), t)?;
    }
    Ok(())
}

/// The one profile in a profile export (or a backup holding just one).
pub fn single_profile(b: &Backup) -> Result<&Profile> {
    let mut ps = b.profiles();
    match (ps.next(), ps.next()) {
        (Some(p), None) => Ok(p),
        (None, _) => Err(invalid("the file has no profile")),
        _ => Err(invalid(format!(
            "the file holds {} profiles: import one from a profile export, or restore the backup",
            b.profiles.len()
        ))),
    }
}

/// `rustdeck-backup-YYYYMMDD-HHMMSS.zip` (UTC) for `unix` seconds.
pub fn default_file_name(unix: u64) -> String {
    let (days, secs) = (unix / 86_400, unix % 86_400);
    let (y, m, d) = civil_from_days(days as i64);
    format!(
        "rustdeck-backup-{y:04}{m:02}{d:02}-{:02}{:02}{:02}.zip",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sd_proto::{Content, Tile};

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52, 0,
        0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 0x0d, 0x49, 0x44,
        0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0, 0x05, 0, 0x01, 0xff, 0x89,
        0x99, 0x3d, 0x1d, 0, 0, 0, 0, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    /// A home with two profiles (one using an image), settings and a token.
    fn populated() -> (tempfile::TempDir, Paths, AssetId) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let id = AssetStore::new(paths.assets_dir()).put(PNG_1X1).unwrap();
        // An unused asset, which a backup should leave out.
        AssetStore::new(paths.assets_dir())
            .put(b"GIF89a not really")
            .unwrap();
        let store = ProfileStore::new(paths.profiles_dir());
        let mut p = Profile::new(ProfileName::default());
        p.set_tile(Tile {
            content: Content::Visual {
                image: Some(id.clone()),
                fit: sd_proto::Fit::Cover,
                bg: sd_proto::Color::BLACK,
                crop: None,
                tint: None,
            },
            ..Tile::visual(1)
        });
        store.save(&p).unwrap();
        store
            .save(&Profile::new(ProfileName::new("work").unwrap()))
            .unwrap();
        settings::save(&paths.settings_file(), &DaemonSettings::default()).unwrap();
        let mut t = crate::TokenStore::load(paths.tokens_file()).unwrap();
        t.create("nas", vec!["nas.*".into()]).unwrap();
        t.flush().unwrap();
        (dir, paths, id)
    }

    #[test]
    fn looks_travel_with_backups_and_with_the_profile_that_names_them() {
        let (src_dir, src, _) = populated();
        let looks = sd_proto::look::builtin_looks();
        crate::looks::save(&src.looks_dir(), "mine", &looks["meter"]).unwrap();
        crate::looks::save(&src.looks_dir(), "other", &looks["clock"]).unwrap();
        let store = ProfileStore::new(src.profiles_dir());
        let mut p = Profile::new(ProfileName::new("work").unwrap());
        p.set_tile(Tile {
            content: Content::Live {
                id: sd_proto::TileId::new("ram").unwrap(),
                icon: None,
                bg: None,
                stale_after_secs: None,
                rules: vec![],
                look: Some(sd_proto::TileLook {
                    name: Some("mine".into()),
                    ..Default::default()
                }),
                tint: None,
            },
            ..Tile::visual(2)
        });
        // Left on Automatic, fed by a CPU source: its default `meter`,
        // customised here, goes with the export too.
        p.set_tile(Tile {
            content: Content::Live {
                id: sd_proto::TileId::new("cpu").unwrap(),
                icon: None,
                bg: None,
                stale_after_secs: None,
                rules: vec![],
                look: None,
                tint: None,
            },
            ..Tile::visual(3)
        });
        store.save(&p).unwrap();
        crate::looks::save(&src.looks_dir(), "meter", &looks["big-number"]).unwrap();
        let mut s = DaemonSettings::default();
        s.sources.push(sd_proto::Source {
            tile: sd_proto::TileId::new("cpu").unwrap(),
            kind: sd_proto::SourceKind::Cpu,
            title: None,
            every_secs: None,
        });
        settings::save(&src.settings_file(), &s).unwrap();

        // A full backup has every look; a restore replaces the library.
        let out = src_dir.path().join("b.zip");
        write(&src, &out, false, "0.1.0").unwrap();
        let b = read(&out).unwrap();
        let names: Vec<_> = b.looks().iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["meter", "mine", "other"]);
        let dst_dir = tempfile::tempdir().unwrap();
        let dst = Paths::under(dst_dir.path());
        crate::looks::save(&dst.looks_dir(), "stale", &looks["clock"]).unwrap();
        restore(&dst, &b).unwrap();
        let (got, _) = crate::looks::load(&dst.looks_dir());
        assert!(got.contains_key("mine") && got.contains_key("other"));
        assert!(!dst.looks_dir().join("stale.toml").exists());

        // An export of "work" carries only the looks it uses.
        let out = src_dir.path().join("work.zip");
        write_profile(&src, &ProfileName::new("work").unwrap(), &out, "0.1.0").unwrap();
        let names: Vec<_> = read(&out)
            .unwrap()
            .looks()
            .iter()
            .map(|(n, _)| n.clone())
            .collect();
        assert_eq!(names, ["meter", "mine"]);
    }

    #[test]
    fn round_trip_restores_everything_into_an_empty_home() {
        let (src_dir, src, id) = populated();
        let out = src_dir.path().join("b.zip");
        let m = write(&src, &out, true, "0.1.0").unwrap();
        assert_eq!(m.profiles.len(), 2);
        assert_eq!(m.assets, 1, "only the image a profile uses");
        assert!(m.tokens && m.missing_assets.is_empty());

        let b = read(&out).unwrap();
        assert_eq!(b.manifest, m);
        let dst_dir = tempfile::tempdir().unwrap();
        let dst = Paths::under(dst_dir.path());
        // Something to be replaced.
        ProfileStore::new(dst.profiles_dir())
            .save(&Profile::new(ProfileName::new("stale").unwrap()))
            .unwrap();
        restore(&dst, &b).unwrap();

        let store = ProfileStore::new(dst.profiles_dir());
        let mut names: Vec<String> = store
            .list()
            .unwrap()
            .iter()
            .map(|n| n.to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["default", "work"]);
        assert_eq!(AssetStore::new(dst.assets_dir()).get(&id).unwrap(), PNG_1X1);
        let tokens = crate::TokenStore::load(dst.tokens_file()).unwrap();
        assert_eq!(tokens.list()[0].label, "nas");
        assert_eq!(
            std::fs::read(dst.settings_file()).unwrap(),
            std::fs::read(src.settings_file()).unwrap()
        );
    }

    #[test]
    fn tokens_are_optional() {
        let (dir, src, _) = populated();
        let out = dir.path().join("b.zip");
        assert!(!write(&src, &out, false, "0.1.0").unwrap().tokens);
        assert!(!read(&out).unwrap().has_tokens());
    }

    fn zip_with(entries: &[(&str, &[u8])]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, bytes) in entries {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(bytes).unwrap();
        }
        z.finish().unwrap();
        (dir, path)
    }

    fn manifest() -> Vec<u8> {
        serde_json::to_vec(&Manifest {
            format: FORMAT,
            app: "rustdeck".into(),
            version: "0.1.0".into(),
            created_unix: 0,
            profiles: vec![],
            assets: 0,
            tokens: false,
            missing_assets: vec![],
            single_profile: false,
        })
        .unwrap()
    }

    fn read_err(entries: &[(&str, &[u8])]) -> String {
        let (_d, p) = zip_with(entries);
        read(&p).unwrap_err().to_string()
    }

    #[test]
    fn hostile_or_broken_backups_are_refused() {
        let m = manifest();
        assert!(
            read_err(&[("manifest.json", &m), ("../../evil.toml", b"x")]).contains("unexpected")
        );
        assert!(
            read_err(&[("manifest.json", &m), ("profiles/../x.toml", b"x")]).contains("unexpected")
        );
        assert!(
            read_err(&[("manifest.json", &m), ("assets/../../x.png", PNG_1X1)])
                .contains("unexpected")
        );
        assert!(
            read_err(&[("profiles/default.toml", b"name = \"default\"")]).contains("no manifest")
        );
        // An asset whose bytes don't match its name.
        let wrong = format!("assets/{}.png", "0".repeat(64));
        assert!(read_err(&[("manifest.json", &m), (&wrong, PNG_1X1)]).contains("don't match"));
        // A profile that doesn't parse, or names another profile.
        assert!(
            read_err(&[("manifest.json", &m), ("profiles/a.toml", b"tiles = 3")])
                .contains("profiles/a.toml")
        );
        assert!(
            read_err(&[("manifest.json", &m), ("profiles/a.toml", b"name = \"b\"")])
                .contains("names profile")
        );
        // A profile using an image the backup doesn't carry.
        let id = assets::id_for(PNG_1X1).unwrap();
        let prof =
            format!("name = \"a\"\n[[tiles]]\nkey = 0\nkind = \"visual\"\nimage = \"{id}\"\n");
        assert!(
            read_err(&[("manifest.json", &m), ("profiles/a.toml", prof.as_bytes())])
                .contains("isn't in the backup")
        );
        // Not a zip at all.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("n.zip");
        std::fs::write(&p, b"hello").unwrap();
        assert!(read(&p).unwrap_err().to_string().contains("zip"));
    }

    #[test]
    fn newer_formats_are_refused() {
        let mut m: Manifest = serde_json::from_slice(&manifest()).unwrap();
        m.format = FORMAT + 1;
        let m = serde_json::to_vec(&m).unwrap();
        assert!(read_err(&[("manifest.json", &m)]).contains("newer"));
    }

    #[test]
    fn file_names_carry_the_utc_time() {
        assert_eq!(default_file_name(0), "rustdeck-backup-19700101-000000.zip");
        // 2026-12-05 13:45:07 UTC
        assert_eq!(
            default_file_name(1_796_478_307),
            "rustdeck-backup-20261205-134507.zip"
        );
    }
}
