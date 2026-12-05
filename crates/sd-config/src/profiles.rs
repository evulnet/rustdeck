//! `profiles/<name>.toml`, one per profile, with schema migration on load.

use std::path::PathBuf;

use sd_proto::{Profile, ProfileName, SCHEMA_VERSION};

use crate::atomic::write_atomic;
use crate::{ConfigError, Result};

pub struct ProfileStore {
    dir: PathBuf,
}

impl ProfileStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        ProfileStore { dir: dir.into() }
    }

    fn path(&self, name: &ProfileName) -> PathBuf {
        self.dir.join(format!("{name}.toml"))
    }

    pub fn list(&self) -> Result<Vec<ProfileName>> {
        let mut out = Vec::new();
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e.into()),
        };
        for e in rd {
            let name = e?.file_name();
            let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".toml")) else {
                continue;
            };
            if let Ok(n) = ProfileName::new(stem) {
                out.push(n);
            }
        }
        out.sort();
        Ok(out)
    }

    pub fn exists(&self, name: &ProfileName) -> bool {
        self.path(name).is_file()
    }

    pub fn load(&self, name: &ProfileName) -> Result<Profile> {
        let path = self.path(name);
        let text = std::fs::read_to_string(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ConfigError::NotFound(format!("profile {name}")),
            _ => e.into(),
        })?;
        let mut p = parse(&text)?;
        // The file name is authoritative (a copied file keeps working).
        p.name = name.clone();
        Ok(p)
    }

    /// Load, or create (and save) an empty profile if missing.
    pub fn load_or_create(&self, name: &ProfileName) -> Result<Profile> {
        match self.load(name) {
            Err(ConfigError::NotFound(_)) => {
                let p = Profile::new(name.clone());
                self.save(&p)?;
                Ok(p)
            }
            r => r,
        }
    }

    pub fn save(&self, p: &Profile) -> Result<()> {
        let text = toml::to_string_pretty(p).map_err(|e| ConfigError::Parse(e.to_string()))?;
        write_atomic(&self.path(&p.name), text.as_bytes())?;
        Ok(())
    }

    pub fn delete(&self, name: &ProfileName) -> Result<()> {
        std::fs::remove_file(self.path(name)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ConfigError::NotFound(format!("profile {name}")),
            _ => e.into(),
        })
    }
}

/// Parse a profile file of any supported schema version, migrating to current.
pub fn parse(text: &str) -> Result<Profile> {
    let mut table: toml::Table =
        toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
    migrate(&mut table)?;
    toml::Value::Table(table)
        .try_into()
        .map_err(|e: toml::de::Error| ConfigError::Parse(e.to_string()))
}

/// Schema history:
/// - v0: pre-release files without a `schema` key; otherwise identical to v1.
/// - v1: current.
fn migrate(t: &mut toml::Table) -> Result<()> {
    let mut v = match t.get("schema") {
        None => 0,
        Some(toml::Value::Integer(i)) if *i >= 0 => *i as u32,
        Some(other) => return Err(ConfigError::Parse(format!("bad schema value {other}"))),
    };
    if v > SCHEMA_VERSION {
        return Err(ConfigError::Invalid(format!(
            "profile schema {v} is newer than this build supports ({SCHEMA_VERSION}); upgrade rustdeck"
        )));
    }
    while v < SCHEMA_VERSION {
        match v {
            0 => {
                t.insert("schema".into(), toml::Value::Integer(1));
            }
            _ => unreachable!("missing migration from schema {v}"),
        }
        v += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sd_proto::{Label, Tile};

    fn store() -> (tempfile::TempDir, ProfileStore) {
        let d = tempfile::tempdir().unwrap();
        let s = ProfileStore::new(d.path().join("profiles"));
        (d, s)
    }

    #[test]
    fn save_load_list_delete() {
        let (_d, s) = store();
        assert!(s.list().unwrap().is_empty());
        let mut p = Profile::new(ProfileName::new("work").unwrap());
        p.set_tile(Tile {
            label: Some(Label::new("Hi")),
            ..Tile::visual(2)
        });
        s.save(&p).unwrap();
        assert_eq!(s.load(&p.name).unwrap(), p);
        assert_eq!(s.list().unwrap(), vec![p.name.clone()]);
        s.delete(&p.name).unwrap();
        assert!(matches!(s.load(&p.name), Err(ConfigError::NotFound(_))));
    }

    #[test]
    fn load_or_create_makes_default() {
        let (_d, s) = store();
        let n = ProfileName::default();
        let p = s.load_or_create(&n).unwrap();
        assert!(p.tiles.is_empty());
        assert!(s.exists(&n));
    }

    #[test]
    fn migrates_schema_v0() {
        let p = parse("name = \"old\"\nbrightness = 20\n").unwrap();
        assert_eq!(p.schema, SCHEMA_VERSION);
        assert_eq!(p.brightness, 20);
    }

    #[test]
    fn refuses_future_schema() {
        let e = parse("schema = 99\nname = \"x\"\n").unwrap_err();
        assert!(e.to_string().contains("newer"), "{e}");
    }

    #[test]
    fn ignores_stray_files_and_uses_file_name() {
        let (d, s) = store();
        let dir = d.path().join("profiles");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Bad Name.toml"), "name='x'").unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        std::fs::write(dir.join("copy.toml"), "name = \"orig\"\n").unwrap();
        assert_eq!(s.list().unwrap(), vec![ProfileName::new("copy").unwrap()]);
        assert_eq!(
            s.load(&ProfileName::new("copy").unwrap())
                .unwrap()
                .name
                .as_str(),
            "copy"
        );
    }
}

#[cfg(test)]
mod example_tests {
    #[test]
    fn docs_example_profile_parses_and_validates() {
        let text = include_str!("../../../docs/example-profile.toml");
        let p = super::parse(text).unwrap();
        p.validate(15).unwrap();
        assert_eq!(p.tiles.len(), 6);
        assert!(p
            .tiles
            .iter()
            .any(|t| t.action == Some(sd_proto::Action::Brightness { step: 10 })));
    }
}
