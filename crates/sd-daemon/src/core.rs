//! Shared daemon state and the IPC operations on it. The daemon is the only
//! writer of config files (AGENTS.md).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::Engine;
use sd_config::{backup, settings, AssetStore, ConfigError, Paths, ProfileStore, TokenStore};
use sd_hw::{KeyEvent, Kind};
use sd_proto::ipc::{
    BackupInfo, DaemonSettings, DaemonStatus, DeviceStatus, GifLimit, IpcRequest, IpcResponse,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
use sd_proto::{Profile, TileId, TileState};
use tokio::sync::Notify;

use crate::device::{Command, DeviceHandle, Event, KeyFrames};
use crate::render::{RenderCache, RenderedKey};

/// Live states kept in memory at most (bounds memory use by network clients).
pub const MAX_LIVE_STATES: usize = 256;

pub struct Core {
    pub paths: Paths,
    pub profiles: ProfileStore,
    pub assets: Arc<AssetStore>,
    pub tokens: TokenStore,
    pub settings: DaemonSettings,
    pub profile: Profile,
    pub live: HashMap<TileId, TileState>,
    pub device: Option<DeviceStatus>,
    pub kind: Kind,
    pub previews: Vec<Option<String>>,
    /// Content hash last sent to each key, and whether that was the pressed
    /// variant (None = must send).
    pub sent: Vec<Option<(u64, bool)>>,
    /// Latest render of each key, so a press can be answered without rendering.
    pub rendered: Vec<Option<Arc<RenderedKey>>>,
    /// Keys currently held down.
    pub held: Vec<bool>,
    pub lan_bound: Option<SocketAddr>,
    pub rate: crate::lan::RateLimiter,
    started: Instant,
}

pub struct Daemon {
    core: Mutex<Core>,
    pub refresh: Notify,
    pub lan_restart: Notify,
    pub device: DeviceHandle,
    pub http: reqwest::Client,
    pub mock_dump: Option<PathBuf>,
    pub cache: Mutex<RenderCache>,
}

fn err(e: impl std::fmt::Display) -> IpcResponse {
    IpcResponse::Error {
        message: e.to_string(),
    }
}

impl Core {
    pub fn load(paths: Paths) -> Result<Core, ConfigError> {
        let profiles = ProfileStore::new(paths.profiles_dir());
        let settings = settings::load(&paths.settings_file())?;
        let profile = profiles.load_or_create(&settings.active_profile)?;
        let tokens = TokenStore::load(paths.tokens_file())?;
        let kind = Kind::Mk2;
        let n = usize::from(kind.key_count());
        Ok(Core {
            assets: Arc::new(AssetStore::new(paths.assets_dir())),
            profiles,
            tokens,
            settings,
            profile,
            live: HashMap::new(),
            device: None,
            kind,
            previews: vec![None; n],
            sent: vec![None; n],
            rendered: vec![None; n],
            held: vec![false; n],
            lan_bound: None,
            rate: Default::default(),
            started: Instant::now(),
            paths,
        })
    }

    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn status(&self) -> DaemonStatus {
        DaemonStatus {
            version: env!("CARGO_PKG_VERSION").into(),
            device: self.device.clone(),
            rows: self.kind.rows(),
            cols: self.kind.cols(),
            active_profile: self.profile.name.clone(),
            uptime_secs: self.uptime().as_secs(),
            lan_listen: self.lan_bound.map(|a| a.to_string()),
        }
    }

    /// Store a live state (shared by the LAN API and `SimulatePush`).
    /// The frames key `key` should show now, if they differ from what was
    /// last sent (and a device is attached). Records them as sent. The flag
    /// is true when only the pressed/normal variant changed, so an animation
    /// should carry on rather than restart.
    pub fn frames_to_send(&mut self, key: usize) -> Option<(KeyFrames, bool)> {
        self.device.as_ref()?;
        let r = self.rendered.get(key)?.clone()?;
        let pressed = self.held[key] && r.pressed.is_some();
        let want = (r.hash, pressed);
        let before = self.sent[key];
        if before == Some(want) {
            return None;
        }
        self.sent[key] = Some(want);
        let resume = before.is_some_and(|(h, _)| h == r.hash);
        let frames = match &r.pressed {
            Some(p) if pressed => p.clone(),
            _ => r.frames.clone(),
        };
        Some((frames, resume))
    }

    pub fn push_live(&mut self, id: TileId, state: TileState) -> Result<(), String> {
        state.validate().map_err(|e| e.to_string())?;
        if !self.live.contains_key(&id) && self.live.len() >= MAX_LIVE_STATES {
            return Err(format!("too many live tiles (max {MAX_LIVE_STATES})"));
        }
        self.live.insert(id, state);
        Ok(())
    }
}

impl Daemon {
    pub fn new(core: Core, device: DeviceHandle, mock_dump: Option<PathBuf>) -> Arc<Daemon> {
        Arc::new(Daemon {
            core: Mutex::new(core),
            refresh: Notify::new(),
            lan_restart: Notify::new(),
            device,
            http: crate::actions::http_client(),
            mock_dump,
            cache: Mutex::new(RenderCache::default()),
        })
    }

    pub fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Show (or stop showing) a key's press feedback, straight away and
    /// without rendering: both variants are already in `Core::rendered`.
    fn set_held(&self, key: u8, held: bool) {
        let mut c = self.core();
        let k = usize::from(key);
        if k >= c.held.len() {
            return;
        }
        c.held[k] = held;
        if let Some((frames, resume)) = c.frames_to_send(k) {
            self.device.send(Command::SetKey {
                key,
                frames,
                resume,
            });
        }
    }

    /// Handle device events until the channel closes.
    pub async fn event_loop(self: Arc<Self>, mut rx: tokio::sync::mpsc::UnboundedReceiver<Event>) {
        while let Some(ev) = rx.recv().await {
            match ev {
                Event::Connected { kind, status } => {
                    eprintln!(
                        "device connected: {} ({} keys, firmware {:?})",
                        status.model, status.key_count, status.firmware
                    );
                    if !kind.verified_on_hardware() {
                        eprintln!(
                            "warning: rustdeck has not been tested on a {} yet. If keys look \
                             wrong (rotated, mirrored, garbled) or presses land on the wrong \
                             key, please open an issue.",
                            status.model
                        );
                    }
                    let brightness = {
                        let mut c = self.core();
                        let n = usize::from(kind.key_count());
                        c.kind = kind;
                        c.device = Some(status);
                        c.sent = vec![None; n];
                        c.rendered = vec![None; n];
                        c.held = vec![false; n];
                        c.previews.resize(n, None);
                        c.profile.brightness
                    };
                    self.device.send(Command::Brightness(brightness));
                    self.refresh.notify_one();
                }
                Event::Disconnected(why) => {
                    eprintln!("device disconnected: {why}");
                    self.core().device = None;
                }
                Event::Key(KeyEvent::Down(key)) => {
                    self.set_held(key, true);
                    let (action, state) = {
                        let c = self.core();
                        let Some(t) = c.profile.tile(key) else {
                            continue;
                        };
                        let state = match &t.content {
                            sd_proto::Content::Live { id, .. } => {
                                c.live.get(id).cloned().unwrap_or_default()
                            }
                            _ => TileState::default(),
                        };
                        (t.action.clone(), state)
                    };
                    let Some(action) = action else { continue };
                    let d = self.clone();
                    tokio::spawn(async move {
                        let o = crate::actions::run(&action, &state, &d.http).await;
                        eprintln!(
                            "key {key}: {} ({} ms){}",
                            o.summary,
                            o.duration_ms,
                            if o.ok { "" } else { " FAILED" }
                        );
                    });
                }
                Event::Key(KeyEvent::Up(key)) => self.set_held(key, false),
            }
        }
    }

    /// Re-render on every refresh notification and send only changed keys.
    pub async fn render_loop(self: Arc<Self>) {
        loop {
            self.refresh.notified().await;
            let (kind, profile, live, assets) = {
                let c = self.core();
                (c.kind, c.profile.clone(), c.live.clone(), c.assets.clone())
            };
            let d = self.clone();
            let rendered = tokio::task::spawn_blocking(move || {
                let mut cache = d.cache.lock().unwrap_or_else(|p| p.into_inner());
                cache.render_all(kind, &profile, &live, &assets)
            })
            .await;
            let Ok(rendered) = rendered else { continue };
            let mut to_send = Vec::new();
            {
                let mut c = self.core();
                if c.kind != kind {
                    // The device changed mid-render; a new refresh is queued.
                    continue;
                }
                for (key, r) in rendered.into_iter().enumerate() {
                    c.previews[key] = Some(r.preview_png_b64.clone());
                    c.rendered[key] = Some(r);
                    if let Some((frames, resume)) = c.frames_to_send(key) {
                        to_send.push((key as u8, frames, resume));
                    }
                }
                // Sent while still holding the lock, so a press handled
                // meanwhile can't be overtaken by a stale frame.
                for (key, frames, resume) in to_send {
                    self.device.send(Command::SetKey {
                        key,
                        frames,
                        resume,
                    });
                }
            }
            if let Some(dir) = &self.mock_dump {
                dump_previews(dir, &self.core().previews);
            }
        }
    }

    pub async fn handle(self: &Arc<Self>, req: IpcRequest) -> IpcResponse {
        match req {
            IpcRequest::Status => IpcResponse::Status {
                status: self.core().status(),
            },
            IpcRequest::ListProfiles => {
                let c = self.core();
                let mut names = match c.profiles.list() {
                    Ok(n) => n,
                    Err(e) => return err(e),
                };
                if !names.contains(&c.profile.name) {
                    names.push(c.profile.name.clone());
                    names.sort();
                }
                IpcResponse::Profiles {
                    names,
                    active: c.profile.name.clone(),
                }
            }
            IpcRequest::GetProfile { name } => {
                let c = self.core();
                match name {
                    None => IpcResponse::Profile {
                        profile: c.profile.clone(),
                    },
                    Some(n) if n == c.profile.name => IpcResponse::Profile {
                        profile: c.profile.clone(),
                    },
                    Some(n) => match c.profiles.load(&n) {
                        Ok(profile) => IpcResponse::Profile { profile },
                        Err(e) => err(e),
                    },
                }
            }
            IpcRequest::PutProfile { profile } => {
                let mut c = self.core();
                if let Err(e) = profile.validate(c.kind.key_count()) {
                    return err(e);
                }
                if let Err(e) = c.profiles.save(&profile) {
                    return err(e);
                }
                if profile.name == c.profile.name {
                    let brightness_changed = profile.brightness != c.profile.brightness;
                    c.profile = profile;
                    if brightness_changed {
                        self.device.send(Command::Brightness(c.profile.brightness));
                    }
                    drop(c);
                    self.refresh.notify_one();
                }
                IpcResponse::Ok
            }
            IpcRequest::DeleteProfile { name } => {
                let c = self.core();
                if name == c.profile.name {
                    return err("cannot delete the active profile; switch first");
                }
                match c.profiles.delete(&name) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => err(e),
                }
            }
            IpcRequest::SwitchProfile { name } => {
                let mut c = self.core();
                let profile = match c.profiles.load(&name) {
                    Ok(p) => p,
                    Err(e) => return err(e),
                };
                let mut s = c.settings.clone();
                s.active_profile = name;
                if let Err(e) = settings::save(&c.paths.settings_file(), &s) {
                    return err(e);
                }
                c.settings = s;
                c.profile = profile;
                self.device.send(Command::Brightness(c.profile.brightness));
                drop(c);
                self.refresh.notify_one();
                IpcResponse::Ok
            }
            IpcRequest::SetBrightness { percent } => {
                if percent > 100 {
                    return err("brightness must be 0..=100");
                }
                let mut c = self.core();
                c.profile.brightness = percent;
                let p = c.profile.clone();
                if let Err(e) = c.profiles.save(&p) {
                    return err(e);
                }
                self.device.send(Command::Brightness(percent));
                IpcResponse::Ok
            }
            IpcRequest::PutAsset { data_b64 } => self.put_asset(data_b64, None).await,
            IpcRequest::PutAssetTrimmed {
                data_b64,
                start,
                end,
            } => self.put_asset(data_b64, Some((start, end))).await,
            IpcRequest::GetAsset { id } => match self.core().assets.get(&id) {
                Ok(b) => IpcResponse::AssetData {
                    data_b64: base64::engine::general_purpose::STANDARD.encode(b),
                },
                Err(e) => err(e),
            },
            IpcRequest::ListTokens => IpcResponse::Tokens {
                tokens: self.core().tokens.list(),
            },
            IpcRequest::CreateToken { label, scopes } => {
                match self.core().tokens.create(&label, scopes) {
                    Ok((token, info)) => IpcResponse::TokenCreated { token, info },
                    Err(e) => err(e),
                }
            }
            IpcRequest::RevokeToken { label } => match self.core().tokens.revoke(&label) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => err(e),
            },
            IpcRequest::SimulatePush { id, state } => {
                let r = self.core().push_live(id, state);
                match r {
                    Ok(()) => {
                        self.refresh.notify_one();
                        IpcResponse::Ok
                    }
                    Err(e) => err(e),
                }
            }
            IpcRequest::TestAction { key } => {
                let (action, state) = {
                    let c = self.core();
                    let Some(t) = c.profile.tile(key) else {
                        return err(format!("key {key} has no tile"));
                    };
                    let state = match &t.content {
                        sd_proto::Content::Live { id, .. } => {
                            c.live.get(id).cloned().unwrap_or_default()
                        }
                        _ => TileState::default(),
                    };
                    (t.action.clone(), state)
                };
                let Some(action) = action else {
                    return err(format!("key {key} has no action"));
                };
                IpcResponse::ActionResult {
                    outcome: crate::actions::run(&action, &state, &self.http).await,
                }
            }
            IpcRequest::Previews => {
                let c = self.core();
                IpcResponse::Previews {
                    keys: c.previews.clone(),
                    frame_counts: c
                        .rendered
                        .iter()
                        .map(|r| r.as_ref().map_or(0, |r| r.frames.len() as u32))
                        .collect(),
                }
            }
            IpcRequest::KeyFrames { key } => {
                let (kind, profile, live, assets) = {
                    let c = self.core();
                    (c.kind, c.profile.clone(), c.live.clone(), c.assets.clone())
                };
                if key >= kind.key_count() {
                    return err(format!("no key {key}"));
                }
                let frames = tokio::task::spawn_blocking(move || {
                    crate::render::preview_frames(kind, &profile, &live, &assets, key)
                })
                .await;
                match frames {
                    Ok(f) => IpcResponse::KeyFrames {
                        key,
                        frames: f
                            .into_iter()
                            .map(|(png, d)| sd_proto::ipc::PreviewFrame {
                                png_b64: base64::engine::general_purpose::STANDARD.encode(png),
                                delay_ms: d.as_millis() as u32,
                            })
                            .collect(),
                    },
                    Err(e) => err(e),
                }
            }
            IpcRequest::GetSettings => IpcResponse::Settings {
                settings: self.core().settings.clone(),
            },
            IpcRequest::Backup {
                path,
                include_tokens,
            } => {
                let paths = self.core().paths.clone();
                let r = tokio::task::spawn_blocking(move || {
                    let m = backup::write(&paths, &path, include_tokens, VERSION)?;
                    let b = backup::read(&path)?; // what we wrote must read back
                    Ok::<_, ConfigError>(backup_info(&path, &b, &m))
                })
                .await;
                match r {
                    Ok(Ok(info)) => IpcResponse::BackupInfo { info },
                    Ok(Err(e)) => err(e),
                    Err(e) => err(e),
                }
            }
            IpcRequest::InspectBackup { path } => {
                let r = tokio::task::spawn_blocking(move || {
                    backup::read(&path).map(|b| backup_info(&path, &b, &b.manifest))
                })
                .await;
                match r {
                    Ok(Ok(info)) => IpcResponse::BackupInfo { info },
                    Ok(Err(e)) => err(e),
                    Err(e) => err(e),
                }
            }
            IpcRequest::Restore { path } => {
                let d = self.clone();
                let r = tokio::task::spawn_blocking(move || d.restore_from(&path)).await;
                match r {
                    Ok(Ok((info, safety_backup))) => IpcResponse::Restored {
                        info,
                        safety_backup,
                    },
                    Ok(Err(e)) => err(e),
                    Err(e) => err(e),
                }
            }
            IpcRequest::PutSettings { settings: mut s } => {
                if s.lan.listen.parse::<SocketAddr>().is_err() {
                    return err(format!(
                        "bad listen address {:?} (want ip:port)",
                        s.lan.listen
                    ));
                }
                let mut c = self.core();
                // The active profile changes only through SwitchProfile.
                s.active_profile = c.settings.active_profile.clone();
                if let Err(e) = settings::save(&c.paths.settings_file(), &s) {
                    return err(e);
                }
                let lan_changed = s.lan != c.settings.lan;
                c.settings = s;
                drop(c);
                if lan_changed {
                    self.lan_restart.notify_one();
                }
                IpcResponse::Ok
            }
        }
    }

    /// Restore a backup and reload everything from disk. Runs on a blocking
    /// thread; holds the core lock so nothing else writes meanwhile.
    fn restore_from(&self, path: &std::path::Path) -> Result<(BackupInfo, PathBuf), ConfigError> {
        let b = backup::read(path)?;
        let info = backup_info(path, &b, &b.manifest);
        let mut c = self.core();
        let safety_dir = c.paths.data.join("backups");
        std::fs::create_dir_all(&safety_dir)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let safety = safety_dir.join(format!(
            "pre-restore-{}",
            backup::default_file_name(now).trim_start_matches("rustdeck-backup-")
        ));
        backup::write(&c.paths, &safety, true, VERSION)?;
        prune_safety_backups(&safety_dir, 10);
        backup::restore(&c.paths, &b)?;

        let settings = settings::load(&c.paths.settings_file())?;
        let profile = c.profiles.load_or_create(&settings.active_profile)?;
        let tokens = TokenStore::load(c.paths.tokens_file())?;
        let lan_changed = settings.lan != c.settings.lan;
        c.settings = settings;
        c.profile = profile;
        c.tokens = tokens;
        let n = c.sent.len();
        c.sent = vec![None; n];
        self.device.send(Command::Brightness(c.profile.brightness));
        drop(c);
        self.refresh.notify_one();
        if lan_changed {
            self.lan_restart.notify_one();
        }
        eprintln!(
            "restored {} (safety backup {})",
            path.display(),
            safety.display()
        );
        Ok((info, safety))
    }

    async fn put_asset(&self, data_b64: String, trim: Option<(usize, usize)>) -> IpcResponse {
        let bytes = match base64::engine::general_purpose::STANDARD.decode(data_b64.as_bytes()) {
            Ok(b) => b,
            Err(e) => return err(format!("bad base64: {e}")),
        };
        let assets = self.core().assets.clone();
        tokio::task::spawn_blocking(move || store_asset(&assets, bytes, trim))
            .await
            .unwrap_or_else(|e| err(format!("asset task failed: {e}")))
    }
}

fn backup_info(path: &std::path::Path, b: &backup::Backup, m: &backup::Manifest) -> BackupInfo {
    BackupInfo {
        path: path.to_path_buf(),
        version: m.version.clone(),
        created_unix: m.created_unix,
        profiles: m.profiles.clone(),
        assets: m.assets,
        tokens: m.tokens,
        missing_assets: m.missing_assets.len(),
        lan_listen: b.settings.as_ref().map(|s| s.lan.listen.clone()),
        lan_enabled: b.settings.as_ref().map(|s| s.lan.enabled),
    }
}

/// Keep the `keep` newest `pre-restore-*.zip` files.
fn prune_safety_backups(dir: &std::path::Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("pre-restore-") && n.ends_with(".zip"))
        })
        .collect();
    names.sort(); // timestamped names sort by age
    let excess = names.len().saturating_sub(keep);
    for p in &names[..excess] {
        let _ = std::fs::remove_file(p);
    }
}

fn store_asset(assets: &AssetStore, bytes: Vec<u8>, trim: Option<(usize, usize)>) -> IpcResponse {
    use sd_render::gif;
    let is_gif = sd_config::assets::sniff(&bytes) == Some("gif");
    let bytes = match (trim, is_gif) {
        (Some((s, e)), true) => match gif::trim(&bytes, s, e) {
            Ok(b) => b,
            Err(e) => return err(e),
        },
        (Some(_), false) => return err("only GIFs can be trimmed"),
        (None, _) => bytes,
    };
    if is_gif {
        let info = match gif::analyze(&bytes) {
            Ok(i) => i,
            Err(e) => return err(format!("not a readable GIF: {e}")),
        };
        if !info.within_limits() {
            let s = match gif::suggest_loop(&bytes, gif::MAX_FRAMES) {
                Ok(s) => s,
                Err(e) => return err(e),
            };
            return IpcResponse::GifOverLimit {
                limit: GifLimit {
                    frames: info.frames,
                    bytes: info.bytes,
                    max_frames: gif::MAX_FRAMES,
                    max_bytes: gif::MAX_BYTES,
                    suggested_start: s.start,
                    suggested_end: s.end,
                    similarity: s.similarity,
                },
            };
        }
    } else if let Err(e) = sd_render::decode(&bytes) {
        return err(format!("not a readable image: {e}"));
    }
    match assets.put(&bytes) {
        Ok(id) => IpcResponse::Asset { id },
        Err(e) => err(e),
    }
}

fn dump_previews(dir: &std::path::Path, previews: &[Option<String>]) {
    let _ = std::fs::create_dir_all(dir);
    for (k, p) in previews.iter().enumerate() {
        if let Some(b) = p
            .as_ref()
            .and_then(|p| base64::engine::general_purpose::STANDARD.decode(p).ok())
        {
            let _ = sd_config::atomic::write_atomic(&dir.join(format!("key-{k:02}.png")), &b);
        }
    }
}
