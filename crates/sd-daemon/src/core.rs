//! Shared daemon state and the IPC operations on it. The daemon is the only
//! writer of config files (AGENTS.md).
//!
//! Several decks can be attached. Each is a [`DeckState`] with its own model,
//! profile and per-key bookkeeping, remembered in `settings.decks` by
//! hardware id so a deck always comes back to its own profile. Live states
//! are shared: a push to `nas.disk` shows on every deck that has that tile.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use sd_config::{backup, settings, AssetStore, ConfigError, Paths, ProfileStore, TokenStore};
use sd_hw::{KeyEvent, Kind};
use sd_proto::ipc::{
    BackupInfo, DaemonSettings, DaemonStatus, DeckInfo, DeckSettings, DeviceStatus, GifLimit,
    IpcRequest, IpcResponse,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
use sd_proto::{Profile, ProfileName, TileId, TileState};
use tokio::sync::Notify;

use crate::device::{Command, DeviceHub, Event, KeyFrames};
use crate::render::{RenderCache, RenderedKey};

/// Which of a key's actions a press runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Short,
    Long,
}

/// When a live state arrived, and from whom.
#[derive(Debug, Clone)]
pub struct Seen {
    pub at: SystemTime,
    /// A token label, or "simulator".
    pub source: String,
    /// Loaded from before a restart; not pushed since.
    pub restored: bool,
}

/// Live states kept in memory at most (bounds memory use by network clients).
pub const MAX_LIVE_STATES: usize = 256;

/// One deck: attached now, remembered from before, or (id `""`) the
/// placeholder shown before any deck has ever been seen.
pub struct DeckState {
    pub id: String,
    pub kind: Kind,
    /// `None` while unplugged.
    pub device: Option<DeviceStatus>,
    pub profile: Profile,
    pub previews: Vec<Option<String>>,
    /// Content hash last sent to each key, and whether that was the pressed
    /// variant (None = must send).
    pub sent: Vec<Option<(u64, bool)>>,
    /// Latest render of each key, so a press can be answered without rendering.
    pub rendered: Vec<Option<Arc<RenderedKey>>>,
    /// Keys currently held down.
    pub held: Vec<bool>,
    /// When a key with a long press went down, until that press is decided.
    pub down_at: Vec<Option<Instant>>,
    /// Last key press or brightness change (idle dimming).
    pub last_active: Instant,
    /// Dimmed for idleness: the next press only wakes the deck.
    pub dimmed: bool,
    /// Put to sleep for idleness (screen off, animations paused); also `dimmed`.
    pub asleep: bool,
    /// When each key's action last ran (press cooldown).
    pub last_fired: Vec<Option<Instant>>,
    /// Pages this deck came from, for `Back` (most recent last).
    pub back: Vec<ProfileName>,
    /// Brightness carried over from the previous page (a page switch keeps
    /// the deck's brightness); `None` = the profile's own.
    pub page_brightness: Option<u8>,
}

/// How many pages `Back` remembers per deck.
const MAX_BACK: usize = 16;

impl DeckState {
    fn new(id: String, kind: Kind, profile: Profile) -> DeckState {
        let n = usize::from(kind.key_count());
        DeckState {
            id,
            kind,
            device: None,
            profile,
            previews: vec![None; n],
            sent: vec![None; n],
            rendered: vec![None; n],
            held: vec![false; n],
            down_at: vec![None; n],
            last_active: Instant::now(),
            dimmed: false,
            asleep: false,
            last_fired: vec![None; n],
            back: Vec::new(),
            page_brightness: None,
        }
    }

    /// The brightness the deck should show now.
    pub fn brightness(&self) -> u8 {
        self.page_brightness.unwrap_or(self.profile.brightness)
    }

    /// A (re)connect: the deck may be a different model, and its screen is
    /// unknown, so everything is sent again.
    fn attach(&mut self, kind: Kind, status: DeviceStatus) {
        let n = usize::from(kind.key_count());
        self.kind = kind;
        self.device = Some(status);
        self.sent = vec![None; n];
        self.rendered = vec![None; n];
        self.held = vec![false; n];
        self.down_at = vec![None; n];
        self.last_fired = vec![None; n];
        self.previews.resize(n, None);
        self.last_active = Instant::now();
        self.dimmed = false;
        self.asleep = false;
    }

    /// The frames key `key` should show now, if they differ from what was
    /// last sent (and the deck is attached). Records them as sent. The flag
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
}

pub struct Core {
    pub paths: Paths,
    pub profiles: ProfileStore,
    pub assets: Arc<AssetStore>,
    /// The look library (built-ins plus `<config>/looks`).
    pub looks: Arc<std::collections::BTreeMap<String, sd_proto::Look>>,
    pub tokens: TokenStore,
    pub settings: DaemonSettings,
    /// Never empty: every known deck sorted by hardware id (or just the
    /// placeholder), so "the default deck" is the same on every run.
    pub decks: Vec<DeckState>,
    pub live: HashMap<TileId, TileState>,
    /// Each live tile's recent numeric readings, for graphs. In memory only:
    /// it starts empty after a restart.
    pub history: HashMap<TileId, Arc<sd_proto::state::History>>,
    /// The focused app, for switching profiles by app.
    pub focus: crate::focus::FocusState,
    /// When each live state arrived and who sent it.
    pub live_seen: HashMap<TileId, Seen>,
    /// Live states (or toggles) changed since they were last saved.
    pub live_dirty: bool,
    /// Toggle keys in their second state: (deck id, profile, key).
    pub toggled: HashSet<(String, String, u8)>,
    pub lan_bound: Option<SocketAddr>,
    /// Serving HTTPS: `Some(pin)` (the self-signed key's pin, `None` for
    /// your own certificate).
    pub lan_tls: Option<Option<String>>,
    pub rate: crate::lan::RateLimiter,
    started: Instant,
}

pub fn err(e: impl std::fmt::Display) -> IpcResponse {
    IpcResponse::Error {
        message: e.to_string(),
    }
}

fn kind_of(s: &DeckSettings) -> Kind {
    s.model
        .as_deref()
        .and_then(Kind::from_slug)
        .unwrap_or_default()
}

impl Core {
    pub fn load(paths: Paths) -> Result<Core, ConfigError> {
        let profiles = ProfileStore::new(paths.profiles_dir());
        let settings = settings::load(&paths.settings_file())?;
        let tokens = TokenStore::load(paths.tokens_file())?;
        let mut decks = Vec::new();
        for (id, ds) in &settings.decks {
            let profile = profiles.load_or_create(&ds.profile)?;
            decks.push(DeckState::new(id.clone(), kind_of(ds), profile));
        }
        if decks.is_empty() {
            let profile = profiles.load_or_create(&settings.active_profile)?;
            decks.push(DeckState::new(String::new(), Kind::Mk2, profile));
        }
        let (mut live, mut live_seen) = (HashMap::new(), HashMap::new());
        let (saved, toggled) = crate::saved::load(&paths.live_state_file(), MAX_LIVE_STATES);
        for (id, (state, seen)) in saved {
            live.insert(id.clone(), state);
            live_seen.insert(id, seen);
        }
        let (looks, problems) = sd_config::looks::load(&paths.looks_dir());
        for p in problems {
            eprintln!("looks: {p}");
        }
        Ok(Core {
            assets: Arc::new(AssetStore::new(paths.assets_dir())),
            looks: Arc::new(looks),
            profiles,
            tokens,
            settings,
            decks,
            live,
            history: HashMap::new(),
            focus: Default::default(),
            live_seen,
            live_dirty: false,
            toggled,
            lan_bound: None,
            lan_tls: None,
            rate: Default::default(),
            started: Instant::now(),
            paths,
        })
    }

    /// What rendering needs besides the profile and live states.
    pub fn render_ctx(&self) -> crate::render::RenderCtx {
        crate::render::RenderCtx {
            assets: self.assets.clone(),
            lib: self.look_lib(),
            history: self.history.clone(),
        }
    }

    /// Read the look library again (after a save, delete or restore).
    pub fn reload_looks(&mut self) {
        let (looks, problems) = sd_config::looks::load(&self.paths.looks_dir());
        for p in problems {
            eprintln!("looks: {p}");
        }
        self.looks = Arc::new(looks);
    }

    /// What the renderer needs to pick each live tile's look.
    pub fn look_lib(&self) -> crate::render::LookLib {
        crate::render::LookLib {
            looks: self.looks.clone(),
            defaults: self
                .settings
                .sources
                .iter()
                .filter_map(|s| Some((s.tile.clone(), s.kind.default_look()?)))
                .collect(),
        }
    }

    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// The deck requests go to unless they say otherwise: the first attached
    /// one by hardware id, else the first remembered one.
    pub fn default_deck(&self) -> usize {
        self.decks
            .iter()
            .position(|d| d.device.is_some())
            .unwrap_or(0)
    }

    /// `None` = the default deck; `Some(id)` = that deck.
    pub fn deck_index(&self, id: Option<&str>) -> Result<usize, String> {
        match id {
            None => Ok(self.default_deck()),
            Some(id) => self
                .decks
                .iter()
                .position(|d| d.id == id)
                .ok_or_else(|| format!("deck {id} is gone")),
        }
    }

    /// Find a deck by hardware id or name (names ignore case).
    pub fn resolve(&self, sel: &str) -> Result<String, String> {
        let sel = sel.trim();
        if let Some(d) = self.decks.iter().find(|d| !d.id.is_empty() && d.id == sel) {
            return Ok(d.id.clone());
        }
        let by_name: Vec<&String> = self
            .settings
            .decks
            .iter()
            .filter(|(_, s)| {
                s.name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(sel))
            })
            .map(|(id, _)| id)
            .collect();
        match by_name.as_slice() {
            [id] => Ok((*id).clone()),
            [] => {
                let known: Vec<String> = self.deck_infos().iter().map(|d| d.label()).collect();
                Err(format!(
                    "no deck {sel:?} (known: {})",
                    if known.is_empty() {
                        "none".into()
                    } else {
                        known.join(", ")
                    }
                ))
            }
            _ => Err(format!("more than one deck is called {sel:?}")),
        }
    }

    pub fn deck_info(&self, d: &DeckState) -> DeckInfo {
        DeckInfo {
            id: d.id.clone(),
            name: self.settings.decks.get(&d.id).and_then(|s| s.name.clone()),
            model: d.kind.name().into(),
            rows: d.kind.rows(),
            cols: d.kind.cols(),
            connected: d.device.is_some(),
            profile: d.profile.name.clone(),
            firmware: d.device.as_ref().and_then(|s| s.firmware.clone()),
        }
    }

    /// Every real deck (not the placeholder).
    pub fn deck_infos(&self) -> Vec<DeckInfo> {
        self.decks
            .iter()
            .filter(|d| !d.id.is_empty())
            .map(|d| self.deck_info(d))
            .collect()
    }

    pub fn status(&self, i: usize) -> DaemonStatus {
        let d = &self.decks[i];
        DaemonStatus {
            version: env!("CARGO_PKG_VERSION").into(),
            deck: (!d.id.is_empty()).then(|| d.id.clone()),
            decks: self.deck_infos(),
            device: d.device.clone(),
            rows: d.kind.rows(),
            cols: d.kind.cols(),
            active_profile: d.profile.name.clone(),
            uptime_secs: self.uptime().as_secs(),
            lan_listen: self.lan_bound.map(|a| a.to_string()),
            lan_tls: self.lan_bound.is_some() && self.lan_tls.is_some(),
            lan_tls_pin: self.lan_bound.and(self.lan_tls.clone()).flatten(),
        }
    }

    pub fn any_attached(&self) -> bool {
        self.decks.iter().any(|d| d.device.is_some())
    }

    fn save_settings(&mut self, s: DaemonSettings) -> Result<(), ConfigError> {
        settings::save(&self.paths.settings_file(), &s)?;
        self.settings = s;
        Ok(())
    }

    /// Which deck (by label) shows profile `name`, if any. Unplugged decks count.
    fn profile_user(&self, name: &ProfileName) -> Option<String> {
        self.decks
            .iter()
            .find(|d| &d.profile.name == name)
            .map(|d| {
                if d.id.is_empty() {
                    "the deck".to_string()
                } else {
                    self.deck_info(d).label()
                }
            })
    }

    /// Store a live state (shared by the LAN API and `SimulatePush`).
    /// `source` is who sent it: a token label, or "simulator".
    pub fn push_live(&mut self, id: TileId, state: TileState, source: &str) -> Result<(), String> {
        state.validate().map_err(|e| e.to_string())?;
        if !self.live.contains_key(&id) && self.live.len() >= MAX_LIVE_STATES {
            return Err(format!("too many live tiles (max {MAX_LIVE_STATES})"));
        }
        self.live_seen.insert(
            id.clone(),
            Seen {
                at: SystemTime::now(),
                source: source.to_string(),
                restored: false,
            },
        );
        sd_proto::state::record_history(
            Arc::make_mut(self.history.entry(id.clone()).or_default()),
            &state,
        );
        self.live.insert(id, state);
        self.live_dirty = true;
        Ok(())
    }

    /// Whether `id`'s state should be shown greyed out: restored from before
    /// a restart, or older than `after` seconds.
    pub fn is_stale(&self, id: &TileId, after: Option<u32>, now: SystemTime) -> bool {
        match self.live_seen.get(id) {
            None => false,
            Some(s) => {
                s.restored
                    || after.is_some_and(|a| {
                        now.duration_since(s.at).unwrap_or_default().as_secs() >= u64::from(a)
                    })
            }
        }
    }

    /// The key count a profile named `name` must fit: the biggest deck
    /// showing it, else the default deck.
    pub fn keys_for(&self, name: &ProfileName) -> u8 {
        self.decks
            .iter()
            .filter(|d| d.profile.name == *name)
            .map(|d| d.kind.key_count())
            .max()
            .unwrap_or_else(|| self.decks[self.default_deck()].kind.key_count())
    }

    /// Which of `deck`'s keys are toggled to their second state.
    pub fn toggled_keys(&self, deck: &DeckState) -> HashSet<u8> {
        let profile = deck.profile.name.as_str();
        self.toggled
            .iter()
            .filter(|(d, p, _)| *d == deck.id && p == profile)
            .map(|(_, _, k)| *k)
            .collect()
    }

    /// The live ids `profile` shows that are stale now.
    pub fn stale_ids(&self, profile: &Profile, now: SystemTime) -> HashSet<TileId> {
        profile
            .tiles
            .iter()
            .filter_map(|t| match &t.content {
                sd_proto::Content::Live {
                    id,
                    stale_after_secs,
                    ..
                } if self.is_stale(id, *stale_after_secs, now) => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    /// Save live states if they changed. Cheap when they didn't.
    pub fn save_live(&mut self) {
        if !self.live_dirty {
            return;
        }
        self.live_dirty = false;
        if let Err(e) = crate::saved::save(
            &self.paths.live_state_file(),
            &self.live,
            &self.live_seen,
            &self.toggled,
        ) {
            eprintln!("live states: {e}");
        }
    }

    /// Show profile `name` on deck `i` as a page: keeps the deck's current
    /// brightness, and remembers the page for the next start.
    pub fn show_page(&mut self, i: usize, name: &ProfileName) -> Result<(), String> {
        let profile = match self.decks.iter().find(|d| d.profile.name == *name) {
            Some(d) => d.profile.clone(),
            None => self
                .profiles
                .load(name)
                .map_err(|e| format!("page {name}: {e}"))?,
        };
        let keep = self.decks[i].brightness();
        let mut s = self.settings.clone();
        let id = self.decks[i].id.clone();
        if let Some(entry) = s.decks.get_mut(&id) {
            entry.profile = name.clone();
            self.save_settings(s).map_err(|e| e.to_string())?;
        }
        let d = &mut self.decks[i];
        d.profile = profile;
        d.page_brightness = (keep != d.profile.brightness).then_some(keep);
        Ok(())
    }

    /// Show deck `i` profile `name` because an app got the focus: like a
    /// switch from the GUI (the profile's brightness, no way back), but what
    /// a new deck starts on stays as it was.
    pub fn focus_switch(&mut self, i: usize, name: &ProfileName) -> Result<(), String> {
        let profile = match self.decks.iter().find(|d| d.profile.name == *name) {
            Some(d) => d.profile.clone(),
            None => self
                .profiles
                .load(name)
                .map_err(|e| format!("profile {name}: {e}"))?,
        };
        let mut s = self.settings.clone();
        let id = self.decks[i].id.clone();
        if let Some(entry) = s.decks.get_mut(&id) {
            entry.profile = name.clone();
            self.save_settings(s).map_err(|e| e.to_string())?;
        }
        let d = &mut self.decks[i];
        d.profile = profile;
        d.page_brightness = None;
        d.back.clear();
        Ok(())
    }

    /// Every live id pushed or on a key, sorted.
    pub fn live_infos(&self) -> Vec<sd_proto::ipc::LiveInfo> {
        use sd_proto::ipc::{LiveInfo, LiveKey, LivePush};
        let mut ids: Vec<TileId> = self.live.keys().cloned().collect();
        for d in &self.decks {
            ids.extend(d.profile.live_ids().map(|(id, _)| id.clone()));
        }
        ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        ids.dedup();
        ids.into_iter()
            .map(|id| {
                let now = SystemTime::now();
                let after = self.decks.iter().find_map(|d| {
                    d.profile.tiles.iter().find_map(|t| match &t.content {
                        sd_proto::Content::Live {
                            id: tid,
                            stale_after_secs,
                            ..
                        } if *tid == id => Some(*stale_after_secs),
                        _ => None,
                    })
                });
                let last = self.live.get(&id).map(|s| {
                    let (at, source) = match self.live_seen.get(&id) {
                        Some(seen) => (seen.at, seen.source.clone()),
                        None => (now, "?".into()),
                    };
                    LivePush {
                        secs_ago: now.duration_since(at).unwrap_or_default().as_secs(),
                        source,
                        value: s.value.clone(),
                        title: s.title.clone(),
                        stale: self.is_stale(&id, after.flatten(), now),
                    }
                });
                let keys = self
                    .decks
                    .iter()
                    .filter(|d| !d.id.is_empty() || self.decks.len() == 1)
                    .filter_map(|d| {
                        d.profile.key_for_live(&id).map(|key| LiveKey {
                            deck: self.deck_info(d).label(),
                            key,
                        })
                    })
                    .collect();
                LiveInfo { id, last, keys }
            })
            .collect()
    }
}

pub struct Daemon {
    core: Mutex<Core>,
    pub refresh: Notify,
    pub lan_restart: Notify,
    /// Settings' built-in sources changed: restart their tasks.
    pub sources_restart: Notify,
    pub device: DeviceHub,
    pub http: reqwest::Client,
    pub mock_dump: Option<PathBuf>,
    /// One render cache per deck id.
    pub cache: Mutex<HashMap<String, RenderCache>>,
}

impl Daemon {
    pub fn new(core: Core, device: DeviceHub, mock_dump: Option<PathBuf>) -> Arc<Daemon> {
        Arc::new(Daemon {
            core: Mutex::new(core),
            refresh: Notify::new(),
            lan_restart: Notify::new(),
            sources_restart: Notify::new(),
            device,
            http: crate::actions::http_client(),
            mock_dump,
            cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Show (or stop showing) a key's press feedback, straight away and
    /// without rendering: both variants are already in `DeckState::rendered`.
    fn set_held(&self, deck: &str, key: u8, held: bool) {
        let mut c = self.core();
        let Some(d) = c.decks.iter_mut().find(|d| d.id == deck) else {
            return;
        };
        let k = usize::from(key);
        if k >= d.held.len() {
            return;
        }
        d.held[k] = held;
        if let Some((frames, resume)) = d.frames_to_send(k) {
            self.device.send(
                deck,
                Command::SetKey {
                    key,
                    frames,
                    resume,
                },
            );
        }
    }

    fn on_connected(&self, deck: String, kind: Kind, status: DeviceStatus) {
        eprintln!(
            "deck {deck} connected: {} ({} keys, firmware {:?})",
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
            let i = match c.decks.iter().position(|d| d.id == deck) {
                Some(i) => i,
                // The first deck ever takes over the placeholder (and its profile).
                None => match c.decks.iter().position(|d| d.id.is_empty()) {
                    Some(i) => {
                        c.decks[i].id = deck.clone();
                        i
                    }
                    None => {
                        let name = c.settings.active_profile.clone();
                        let profile = match c.profiles.load_or_create(&name) {
                            Ok(p) => p,
                            Err(e) => {
                                eprintln!("deck {deck}: profile {name}: {e}; using an empty one");
                                Profile::new(name)
                            }
                        };
                        c.decks.push(DeckState::new(deck.clone(), kind, profile));
                        c.decks.len() - 1
                    }
                },
            };
            // Remember this deck: its profile and model, by hardware id.
            let mut s = c.settings.clone();
            let entry = s.decks.entry(deck.clone()).or_insert_with(|| DeckSettings {
                name: None,
                profile: c.decks[i].profile.name.clone(),
                model: None,
            });
            entry.model = Some(kind.slug().into());
            if s != c.settings {
                if let Err(e) = c.save_settings(s) {
                    eprintln!("settings: {e}");
                }
            }
            c.decks[i].attach(kind, status);
            let b = c.decks[i].brightness();
            c.decks.sort_by(|a, b| a.id.cmp(&b.id));
            b
        };
        self.device.send(&deck, Command::Brightness(brightness));
        self.refresh.notify_one();
    }

    /// Handle device events until the channel closes.
    pub async fn event_loop(self: Arc<Self>, mut rx: tokio::sync::mpsc::UnboundedReceiver<Event>) {
        while let Some(ev) = rx.recv().await {
            match ev {
                Event::Connected { deck, kind, status } => self.on_connected(deck, kind, status),
                Event::Disconnected { deck, why } => {
                    eprintln!("deck {deck} disconnected: {why}");
                    if let Some(d) = self.core().decks.iter_mut().find(|d| d.id == deck) {
                        d.device = None;
                    }
                }
                Event::Key {
                    deck,
                    event: KeyEvent::Down(key),
                } => {
                    if self.wake(&deck) {
                        // The press that wakes a dimmed deck does nothing else.
                        continue;
                    }
                    self.set_held(&deck, key, true);
                    let long = {
                        let mut c = self.core();
                        match c.decks.iter_mut().find(|d| d.id == deck) {
                            Some(d)
                                if d.profile.tile(key).is_some_and(|t| t.long_press.is_some()) =>
                            {
                                let at = Instant::now();
                                if let Some(slot) = d.down_at.get_mut(usize::from(key)) {
                                    *slot = Some(at);
                                }
                                Some((at, d.profile.long_press_ms))
                            }
                            _ => None,
                        }
                    };
                    match long {
                        // Decided on release, or when the hold reaches the long-press time.
                        Some((at, ms)) => {
                            let d = self.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(u64::from(ms))).await;
                                let still = {
                                    let mut c = d.core();
                                    let k = usize::from(key);
                                    match c.decks.iter_mut().find(|x| x.id == deck) {
                                        Some(x)
                                            if x.down_at.get(k) == Some(&Some(at))
                                                && x.held.get(k) == Some(&true) =>
                                        {
                                            x.down_at[k] = None;
                                            true
                                        }
                                        _ => false,
                                    }
                                };
                                if still {
                                    d.press(&deck, key, Press::Long);
                                }
                            });
                        }
                        None => self.press(&deck, key, Press::Short),
                    }
                }
                Event::Key {
                    deck,
                    event: KeyEvent::Up(key),
                } => {
                    self.set_held(&deck, key, false);
                    // A key with a long press runs its short action on release.
                    let short = self
                        .core()
                        .decks
                        .iter_mut()
                        .find(|d| d.id == deck)
                        .and_then(|d| d.down_at.get_mut(usize::from(key))?.take())
                        .is_some();
                    if short {
                        self.press(&deck, key, Press::Short);
                    }
                }
            }
        }
    }

    /// A key went down on `deck`: note the activity, and if the deck was
    /// dimmed or asleep for idleness, restore its brightness and return true.
    fn wake(&self, deck: &str) -> bool {
        let mut c = self.core();
        let Some(d) = c.decks.iter_mut().find(|d| d.id == deck) else {
            return false;
        };
        let was = d.dimmed;
        if was {
            self.send_brightness(d);
        }
        d.last_active = Instant::now();
        was
    }

    /// Dim, then put to sleep, every attached deck idle for longer than the
    /// settings allow.
    pub fn dim_idle(&self) {
        let mut c = self.core();
        let idle = c.settings.idle;
        let secs = |s: u32| Duration::from_secs(u64::from(s));
        let dim = idle.dim_after_secs.map(secs);
        let sleep = idle.sleeps().map(secs);
        for d in c.decks.iter_mut() {
            if d.device.is_none() || d.asleep {
                continue;
            }
            let idle_for = d.last_active.elapsed();
            if sleep.is_some_and(|s| idle_for >= s) {
                d.dimmed = true;
                d.asleep = true;
                self.device.send(&d.id, Command::Sleep(true));
            } else if dim.is_some_and(|a| idle_for >= a)
                && !d.dimmed
                && idle.dim_to < d.brightness()
            {
                d.dimmed = true;
                self.device.send(&d.id, Command::Brightness(idle.dim_to));
            }
        }
    }

    /// A press of `key` on `deck` was decided: apply the cooldown, flip a
    /// toggle, and run the action (built-in ones here, the rest in a task).
    fn press(self: &Arc<Self>, deck: &str, key: u8, which: Press) {
        let (action, state) = {
            let mut c = self.core();
            let Some(i) = c.decks.iter().position(|d| d.id == deck) else {
                return;
            };
            let Some(t) = c.decks[i].profile.tile(key).cloned() else {
                return;
            };
            let does_something = match which {
                Press::Long => t.long_press.is_some(),
                Press::Short => t.action.is_some() || t.toggle.is_some(),
            };
            if !does_something {
                return;
            }
            let state = match &t.content {
                sd_proto::Content::Live { id, .. } => c.live.get(id).cloned().unwrap_or_default(),
                _ => TileState::default(),
            };
            {
                let d = &mut c.decks[i];
                let cooldown = d.profile.cooldown_for(key);
                let k = usize::from(key);
                let now = Instant::now();
                if let Some(Some(last)) = d.last_fired.get(k) {
                    if now.duration_since(*last) < cooldown {
                        eprintln!(
                            "key {key}: pressed again within its {} ms cooldown; not run",
                            cooldown.as_millis()
                        );
                        return;
                    }
                }
                if let Some(slot) = d.last_fired.get_mut(k) {
                    *slot = Some(now);
                }
            }
            let action = match (which, &t.toggle) {
                (Press::Long, _) => t.long_press.clone(),
                (Press::Short, None) => t.action.clone(),
                (Press::Short, Some(tg)) => {
                    let at = (deck.to_string(), c.decks[i].profile.name.to_string(), key);
                    let was_on = !c.toggled.insert(at.clone());
                    if was_on {
                        c.toggled.remove(&at);
                    }
                    c.live_dirty = true;
                    self.refresh.notify_one();
                    if was_on {
                        tg.action.clone()
                    } else {
                        t.action.clone()
                    }
                }
            };
            match action {
                Some(a) => (a, state),
                None => return,
            }
        };
        if action.is_builtin() {
            let o = self.builtin_action(deck, &action);
            eprintln!(
                "key {key}: {}{}",
                o.summary,
                if o.ok { "" } else { " FAILED" }
            );
            return;
        }
        let d = self.clone();
        let deck = deck.to_string();
        tokio::spawn(async move {
            let o = d.run_action(&deck, &action, &state).await;
            eprintln!(
                "key {key}: {} ({} ms){}",
                o.summary,
                o.duration_ms,
                if o.ok { "" } else { " FAILED" }
            );
        });
    }

    /// Re-render on every refresh notification and send only changed keys.
    pub async fn render_loop(self: Arc<Self>) {
        loop {
            self.refresh.notified().await;
            let (jobs, live, assets) = {
                let c = self.core();
                let now = SystemTime::now();
                type Job = (String, Kind, Profile, HashSet<TileId>, HashSet<u8>);
                let jobs: Vec<Job> = c
                    .decks
                    .iter()
                    .map(|d| {
                        let stale = c.stale_ids(&d.profile, now);
                        let toggled = c.toggled_keys(d);
                        (d.id.clone(), d.kind, d.profile.clone(), stale, toggled)
                    })
                    .collect();
                (jobs, c.live.clone(), c.render_ctx())
            };
            let d = self.clone();
            let rendered = tokio::task::spawn_blocking(move || {
                let mut caches = d.cache.lock().unwrap_or_else(|p| p.into_inner());
                caches.retain(|id, _| jobs.iter().any(|j| &j.0 == id));
                jobs.into_iter()
                    .map(|(id, kind, profile, stale, toggled)| {
                        let r = caches
                            .entry(id.clone())
                            .or_default()
                            .render_all(kind, &profile, &live, &stale, &toggled, &assets);
                        (id, kind, r)
                    })
                    .collect::<Vec<_>>()
            })
            .await;
            let Ok(rendered) = rendered else { continue };
            {
                let mut c = self.core();
                for (id, kind, keys) in rendered {
                    let Some(deck) = c.decks.iter_mut().find(|d| d.id == id) else {
                        continue;
                    };
                    if deck.kind != kind {
                        // The deck changed model mid-render; a new refresh is queued.
                        continue;
                    }
                    let mut to_send = Vec::new();
                    for (key, r) in keys.into_iter().enumerate() {
                        deck.previews[key] = Some(r.preview_png_b64.clone());
                        deck.rendered[key] = Some(r);
                        if let Some((frames, resume)) = deck.frames_to_send(key) {
                            to_send.push((key as u8, frames, resume));
                        }
                    }
                    // Sent while still holding the lock, so a press handled
                    // meanwhile can't be overtaken by a stale frame.
                    for (key, frames, resume) in to_send {
                        self.device.send(
                            &id,
                            Command::SetKey {
                                key,
                                frames,
                                resume,
                            },
                        );
                    }
                }
            }
            if let Some(dir) = &self.mock_dump {
                let c = self.core();
                let single = c.decks.len() == 1;
                for d in &c.decks {
                    let sub = if single { dir.clone() } else { dir.join(&d.id) };
                    dump_previews(&sub, &d.previews);
                }
            }
        }
    }

    pub async fn handle(self: &Arc<Self>, req: IpcRequest) -> IpcResponse {
        match req {
            IpcRequest::ForDeck { deck, request } => {
                if matches!(*request, IpcRequest::ForDeck { .. }) {
                    return err("ForDeck can't be nested");
                }
                let id = match self.core().resolve(&deck) {
                    Ok(id) => id,
                    Err(e) => return err(e),
                };
                self.handle_on(Some(id), *request).await
            }
            other => self.handle_on(None, other).await,
        }
    }

    /// Validate `profile` for a `keys`-key deck, save it, and show it on every
    /// deck that shows a profile of that name.
    fn apply_profile(
        &self,
        mut c: MutexGuard<'_, Core>,
        profile: Profile,
        keys: u8,
    ) -> IpcResponse {
        if let Err(e) = profile.validate(keys) {
            return err(e);
        }
        if let Err(e) = c.profiles.save(&profile) {
            return err(e);
        }
        let mut shown = false;
        for d in c
            .decks
            .iter_mut()
            .filter(|d| d.profile.name == profile.name)
        {
            let brightness_changed = profile.brightness != d.profile.brightness;
            d.profile = profile.clone();
            if brightness_changed {
                self.send_brightness(d);
            }
            shown = true;
        }
        drop(c);
        if shown {
            self.refresh.notify_one();
        }
        IpcResponse::Ok
    }

    /// Send the deck's profile brightness to it.
    /// Also wakes a dimmed deck: a brightness change is activity.
    pub(crate) fn send_brightness(&self, d: &mut DeckState) {
        if d.asleep {
            d.asleep = false;
            self.device.send(&d.id, Command::Sleep(false));
        }
        d.dimmed = false;
        d.last_active = Instant::now();
        self.device.send(&d.id, Command::Brightness(d.brightness()));
    }

    /// Run any action a key has, on deck `deck`: built-ins here, a sequence
    /// step by step (stopping at the first failure), the rest as a process or
    /// request.
    pub async fn run_action(
        &self,
        deck: &str,
        action: &sd_proto::Action,
        state: &TileState,
    ) -> sd_proto::ipc::ActionOutcome {
        use sd_proto::Action;
        let one = |a: &Action| {
            let a = a.clone();
            async move {
                if a.is_builtin() {
                    self.builtin_action(deck, &a)
                } else {
                    crate::actions::run(&a, state, &self.http).await
                }
            }
        };
        let Action::Sequence { steps } = action else {
            return one(action).await;
        };
        let started = Instant::now();
        let mut out = Vec::new();
        let mut ok = true;
        for (n, step) in steps.iter().enumerate() {
            if let Action::Wait { ms } = step {
                tokio::time::sleep(Duration::from_millis(u64::from(*ms))).await;
                continue;
            }
            let o = one(step).await;
            out.push(format!(
                "{}. {}{}",
                n + 1,
                o.summary,
                if o.ok { "" } else { " FAILED" }
            ));
            if !o.output.is_empty() {
                out.push(o.output.trim_end().to_string());
            }
            if !o.ok {
                ok = false;
                break;
            }
        }
        let ran = out.iter().filter(|l| l.split_once(". ").is_some()).count();
        sd_proto::ipc::ActionOutcome {
            ok,
            summary: if ok {
                format!("sequence: {} step(s) ok", steps.len())
            } else {
                format!("sequence stopped at a failed step ({ran} run)")
            },
            exit_code: None,
            http_status: None,
            output: out.join("\n"),
            duration_ms: started.elapsed().as_millis() as u64,
        }
    }

    /// Run a built-in action (page, back, brightness) on deck `deck`.
    pub fn builtin_action(
        &self,
        deck: &str,
        action: &sd_proto::Action,
    ) -> sd_proto::ipc::ActionOutcome {
        use sd_proto::Action;
        let r: Result<String, String> = (|| {
            let mut c = self.core();
            let i = c
                .decks
                .iter()
                .position(|d| d.id == deck)
                .ok_or_else(|| format!("no deck {deck}"))?;
            match action {
                Action::Page { profile } => {
                    let from = c.decks[i].profile.name.clone();
                    if *profile == from {
                        return Ok(format!("already on {profile}"));
                    }
                    c.show_page(i, profile)?;
                    let back = &mut c.decks[i].back;
                    back.push(from);
                    if back.len() > MAX_BACK {
                        back.remove(0);
                    }
                    Ok(format!("page {profile}"))
                }
                Action::Back => match c.decks[i].back.pop() {
                    None => Ok("no page to go back to".into()),
                    Some(prev) => {
                        c.show_page(i, &prev)?;
                        Ok(format!("back to {prev}"))
                    }
                },
                Action::Brightness { step } => {
                    let now = c.decks[i].brightness();
                    let to = (i16::from(now) + i16::from(*step)).clamp(0, 100) as u8;
                    let mut p = c.decks[i].profile.clone();
                    p.brightness = to;
                    c.profiles.save(&p).map_err(|e| e.to_string())?;
                    for d in c.decks.iter_mut().filter(|d| d.profile.name == p.name) {
                        d.profile.brightness = to;
                        d.page_brightness = None;
                    }
                    Ok(format!("brightness {to}%"))
                }
                _ => Err("not a built-in action".into()),
            }
        })();
        // Whatever changed, every deck gets its brightness and keys again.
        for d in self.core().decks.iter_mut() {
            self.send_brightness(d);
        }
        self.refresh.notify_one();
        let ok = r.is_ok();
        sd_proto::ipc::ActionOutcome {
            ok,
            summary: r.unwrap_or_else(|e| e),
            exit_code: None,
            http_status: None,
            output: String::new(),
            duration_ms: 0,
        }
    }

    async fn handle_on(self: &Arc<Self>, deck: Option<String>, req: IpcRequest) -> IpcResponse {
        // The deck this request is about (`None` = the default deck).
        macro_rules! idx {
            ($c:expr) => {
                match $c.deck_index(deck.as_deref()) {
                    Ok(i) => i,
                    Err(e) => return err(e),
                }
            };
        }
        match req {
            IpcRequest::ForDeck { .. } => err("ForDeck can't be nested"),
            IpcRequest::Status => {
                let c = self.core();
                let i = idx!(c);
                IpcResponse::Status {
                    status: c.status(i),
                }
            }
            IpcRequest::ListLive => IpcResponse::Live {
                tiles: self.core().live_infos(),
            },
            IpcRequest::ListDecks => IpcResponse::Decks {
                decks: self.core().deck_infos(),
            },
            IpcRequest::RenameDeck { deck: sel, name } => {
                let mut c = self.core();
                let id = match c.resolve(&sel) {
                    Ok(id) => id,
                    Err(e) => return err(e),
                };
                let name = match name.as_deref().map(sd_proto::ipc::validate_deck_name) {
                    None => None,
                    Some(Ok(n)) => Some(n),
                    Some(Err(e)) => return err(e),
                };
                if let Some(n) = &name {
                    let taken = c.settings.decks.iter().any(|(other, s)| {
                        other != &id && s.name.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(n))
                    });
                    if taken {
                        return err(format!("another deck is already called {n:?}"));
                    }
                }
                let mut s = c.settings.clone();
                let Some(entry) = s.decks.get_mut(&id) else {
                    return err(format!("deck {id} is not remembered"));
                };
                entry.name = name;
                match c.save_settings(s) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => err(e),
                }
            }
            IpcRequest::ForgetDeck { deck: sel } => {
                let mut c = self.core();
                let id = match c.resolve(&sel) {
                    Ok(id) => id,
                    Err(e) => return err(e),
                };
                if c.decks.iter().any(|d| d.id == id && d.device.is_some()) {
                    return err("that deck is plugged in; unplug it first");
                }
                let mut s = c.settings.clone();
                s.decks.remove(&id);
                if let Err(e) = c.save_settings(s) {
                    return err(e);
                }
                c.decks.retain(|d| d.id != id);
                if c.decks.is_empty() {
                    let name = c.settings.active_profile.clone();
                    let profile = c
                        .profiles
                        .load_or_create(&name)
                        .unwrap_or_else(|_| Profile::new(name));
                    c.decks
                        .push(DeckState::new(String::new(), Kind::Mk2, profile));
                }
                IpcResponse::Ok
            }
            IpcRequest::ListProfiles => {
                let c = self.core();
                let i = idx!(c);
                let mut names = match c.profiles.list() {
                    Ok(n) => n,
                    Err(e) => return err(e),
                };
                for d in &c.decks {
                    if !names.contains(&d.profile.name) {
                        names.push(d.profile.name.clone());
                    }
                }
                names.sort();
                IpcResponse::Profiles {
                    names,
                    active: c.decks[i].profile.name.clone(),
                }
            }
            IpcRequest::GetProfile { name } => {
                let c = self.core();
                let i = idx!(c);
                let name = name.unwrap_or_else(|| c.decks[i].profile.name.clone());
                // A profile some deck shows is served from memory (the latest).
                match c.decks.iter().find(|d| d.profile.name == name) {
                    Some(d) => IpcResponse::Profile {
                        profile: d.profile.clone(),
                    },
                    None => match c.profiles.load(&name) {
                        Ok(profile) => IpcResponse::Profile { profile },
                        Err(e) => err(e),
                    },
                }
            }
            IpcRequest::ExportProfile { name, path } => {
                let paths = self.core().paths.clone();
                let r = tokio::task::spawn_blocking(move || {
                    let m = backup::write_profile(&paths, &name, &path, VERSION)?;
                    let b = backup::read(&path)?;
                    Ok::<_, ConfigError>(backup_info(&path, &b, &m))
                })
                .await;
                match r {
                    Ok(Ok(info)) => IpcResponse::BackupInfo { info },
                    Ok(Err(e)) => err(e),
                    Err(e) => err(e),
                }
            }
            IpcRequest::ImportProfile {
                path,
                name,
                replace,
            } => {
                let b = match tokio::task::spawn_blocking(move || backup::read(&path)).await {
                    Ok(Ok(b)) => b,
                    Ok(Err(e)) => return err(e),
                    Err(e) => return err(e),
                };
                let mut profile = match backup::single_profile(&b) {
                    Ok(p) => p.clone(),
                    Err(e) => return err(e),
                };
                let c = self.core();
                let taken = match c.profiles.list() {
                    Ok(l) => l,
                    Err(e) => return err(e),
                };
                let base = name.clone().unwrap_or_else(|| profile.name.clone());
                profile.name = if replace || !taken.contains(&base) {
                    base
                } else if name.is_some() {
                    return err(format!(
                        "a profile named {base} exists; pick another name or replace it"
                    ));
                } else {
                    match (2..1000)
                        .filter_map(|n| ProfileName::new(format!("{base}-{n}")).ok())
                        .find(|n| !taken.contains(n))
                    {
                        Some(n) => n,
                        None => return err("no free name for the imported profile"),
                    }
                };
                for (id, bytes) in b.assets() {
                    match c.assets.put(bytes) {
                        Ok(got) if &got == id => {}
                        Ok(_) => return err(format!("image {id} changed while importing")),
                        Err(e) => return err(e),
                    }
                }
                // Looks it names that we don't have yet; a look of the same
                // name here is kept (it may differ from the exporter's).
                let mut c = c;
                let mut added_looks = false;
                for (name, text) in b.looks() {
                    let path = c.paths.looks_dir().join(format!("{name}.toml"));
                    if path.exists() {
                        continue;
                    }
                    let write = std::fs::create_dir_all(c.paths.looks_dir())
                        .and_then(|_| sd_config::atomic::write_atomic(&path, text.as_bytes()));
                    if let Err(e) = write {
                        return err(e);
                    }
                    added_looks = true;
                }
                if added_looks {
                    c.reload_looks();
                }
                let keys = c.keys_for(&profile.name);
                let imported = profile.name.clone();
                match self.apply_profile(c, profile, keys) {
                    IpcResponse::Ok => IpcResponse::Imported { name: imported },
                    other => other,
                }
            }
            IpcRequest::PutProfile { profile } => {
                let c = self.core();
                // Checked against the asked-for deck, else the biggest deck
                // showing it, else the default deck.
                let keys = match &deck {
                    Some(_) => c.decks[idx!(c)].kind.key_count(),
                    None => c.keys_for(&profile.name),
                };
                self.apply_profile(c, profile, keys)
            }
            IpcRequest::MoveKey { profile, from, to } => {
                let mut c = self.core();
                let keys = match &deck {
                    Some(_) => c.decks[idx!(c)].kind.key_count(),
                    None => c.keys_for(&profile),
                };
                if from >= keys || to >= keys {
                    return err(format!("keys are 0..{keys}"));
                }
                let mut p = match c.decks.iter().find(|d| d.profile.name == profile) {
                    Some(d) => d.profile.clone(),
                    None => match c.profiles.load(&profile) {
                        Ok(p) => p,
                        Err(e) => return err(e),
                    },
                };
                if from == to {
                    return IpcResponse::Ok;
                }
                p.move_key(from, to);
                if let Err(e) = p.validate(keys) {
                    return err(e);
                }
                // Toggle states are kept per (deck, profile, key): follow the tiles.
                let moved: Vec<_> = c
                    .toggled
                    .iter()
                    .filter(|(_, pr, k)| pr == profile.as_str() && (*k == from || *k == to))
                    .cloned()
                    .collect();
                for (d, pr, k) in moved {
                    c.toggled.remove(&(d.clone(), pr.clone(), k));
                    c.toggled.insert((d, pr, if k == from { to } else { from }));
                }
                c.live_dirty = true;
                self.apply_profile(c, p, keys)
            }
            IpcRequest::DeleteProfile { name } => {
                let c = self.core();
                if let Some(user) = c.profile_user(&name) {
                    return err(format!(
                        "cannot delete a profile in use ({user} shows it); switch first"
                    ));
                }
                match c.profiles.delete(&name) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => err(e),
                }
            }
            IpcRequest::SwitchProfile { name } => {
                let mut c = self.core();
                let i = idx!(c);
                let profile = match c.decks.iter().find(|d| d.profile.name == name) {
                    Some(d) => d.profile.clone(),
                    None => match c.profiles.load(&name) {
                        Ok(p) => p,
                        Err(e) => return err(e),
                    },
                };
                let mut s = c.settings.clone();
                // Also what the next new deck starts on.
                s.active_profile = name.clone();
                let id = c.decks[i].id.clone();
                if let Some(entry) = s.decks.get_mut(&id) {
                    entry.profile = name;
                }
                if let Err(e) = c.save_settings(s) {
                    return err(e);
                }
                c.decks[i].profile = profile;
                c.decks[i].page_brightness = None;
                c.decks[i].back.clear();
                self.send_brightness(&mut c.decks[i]);
                drop(c);
                self.refresh.notify_one();
                IpcResponse::Ok
            }
            IpcRequest::SetBrightness { percent } => {
                if percent > 100 {
                    return err("brightness must be 0..=100");
                }
                let mut c = self.core();
                let i = idx!(c);
                let mut p = c.decks[i].profile.clone();
                p.brightness = percent;
                if let Err(e) = c.profiles.save(&p) {
                    return err(e);
                }
                // Brightness belongs to the profile: every deck showing it follows.
                for d in c.decks.iter_mut().filter(|d| d.profile.name == p.name) {
                    d.profile.brightness = percent;
                    d.page_brightness = None;
                    self.send_brightness(d);
                }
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
                let r = self.core().push_live(id, state, "simulator");
                match r {
                    Ok(()) => {
                        self.refresh.notify_one();
                        IpcResponse::Ok
                    }
                    Err(e) => err(e),
                }
            }
            IpcRequest::TestAction { key } => {
                let (action, state, deck_id) = {
                    let c = self.core();
                    let i = idx!(c);
                    let deck_id = c.decks[i].id.clone();
                    let Some(t) = c.decks[i].profile.tile(key) else {
                        return err(format!("key {key} has no tile"));
                    };
                    let state = match &t.content {
                        sd_proto::Content::Live { id, .. } => {
                            c.live.get(id).cloned().unwrap_or_default()
                        }
                        _ => TileState::default(),
                    };
                    (t.action.clone(), state, deck_id)
                };
                let Some(action) = action else {
                    return err(format!("key {key} has no action"));
                };
                IpcResponse::ActionResult {
                    outcome: self.run_action(&deck_id, &action, &state).await,
                }
            }
            IpcRequest::Previews => {
                let c = self.core();
                let d = &c.decks[idx!(c)];
                IpcResponse::Previews {
                    keys: d.previews.clone(),
                    frame_counts: d
                        .rendered
                        .iter()
                        .map(|r| r.as_ref().map_or(0, |r| r.frames.len() as u32))
                        .collect(),
                }
            }
            IpcRequest::KeyFrames { key } => {
                let (kind, profile, live, (stale, toggled), assets) = {
                    let c = self.core();
                    let d = &c.decks[idx!(c)];
                    let stale = c.stale_ids(&d.profile, SystemTime::now());
                    (
                        d.kind,
                        d.profile.clone(),
                        c.live.clone(),
                        (stale, c.toggled_keys(d)),
                        c.render_ctx(),
                    )
                };
                if key >= kind.key_count() {
                    return err(format!("no key {key}"));
                }
                let frames = tokio::task::spawn_blocking(move || {
                    crate::render::preview_frames(
                        kind, &profile, &live, &stale, &toggled, &assets, key,
                    )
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
            IpcRequest::ListLooks => {
                let c = self.core();
                let (_, problems) = sd_config::looks::load(&c.paths.looks_dir());
                IpcResponse::Looks {
                    looks: (*c.looks).clone(),
                    builtin: sd_proto::look::builtin_looks().into_keys().collect(),
                    problems,
                }
            }
            IpcRequest::PutLook { name, look } => {
                let mut c = self.core();
                if let Err(e) = sd_config::looks::save(&c.paths.looks_dir(), &name, &look) {
                    return err(e);
                }
                c.reload_looks();
                drop(c);
                self.refresh.notify_one();
                IpcResponse::Ok
            }
            IpcRequest::DeleteLook { name } => {
                let mut c = self.core();
                if let Err(e) = sd_config::looks::delete(&c.paths.looks_dir(), &name) {
                    return err(e);
                }
                c.reload_looks();
                drop(c);
                self.refresh.notify_one();
                IpcResponse::Ok
            }
            IpcRequest::GetLiveState { id } => {
                let c = self.core();
                IpcResponse::LiveState {
                    state: c.live.get(&id).cloned(),
                    history: c
                        .history
                        .get(&id)
                        .map(|h| (**h).clone())
                        .unwrap_or_default(),
                }
            }
            IpcRequest::GetFocus => {
                let c = self.core();
                IpcResponse::Focus {
                    supported: c.focus.supported,
                    current: c.focus.current.clone(),
                    recent: c.focus.recent.clone(),
                }
            }
            IpcRequest::SimulateFocus { app } => {
                if app.trim().is_empty() {
                    return err("name the app");
                }
                self.on_focus(Some(app.trim().to_string()));
                IpcResponse::Ok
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
            IpcRequest::Restore {
                path,
                allow_commands,
            } => {
                let d = self.clone();
                let r = tokio::task::spawn_blocking(move || d.restore_from(&path, allow_commands))
                    .await;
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
                if let Err(e) = s.lan.allow_nets() {
                    return err(e);
                }
                if let Err(e) = s.idle.validate() {
                    return err(e);
                }
                if let Err(e) = check_sources(&s.sources) {
                    return err(e);
                }
                if let Err(e) = s.focus.validate() {
                    return err(e);
                }
                s.lan.allow = s.lan.allow.iter().map(|a| a.trim().to_string()).collect();
                let mut c = self.core();
                let names = c.profiles.list().unwrap_or_default();
                let missing = s
                    .focus
                    .rules
                    .iter()
                    .map(|r| &r.profile)
                    .chain(&s.focus.fallback)
                    .find(|p| !names.contains(p));
                if let Some(p) = missing {
                    return err(format!("app rules: there's no profile {p}"));
                }
                // Profiles and decks change only through their own requests.
                s.active_profile = c.settings.active_profile.clone();
                s.decks = c.settings.decks.clone();
                let lan_changed = s.lan != c.settings.lan;
                let idle_changed = s.idle != c.settings.idle;
                let sources_changed = s.sources != c.settings.sources;
                if let Err(e) = c.save_settings(s) {
                    return err(e);
                }
                if idle_changed {
                    // Start counting again, and undo a dim the new settings don't want.
                    for d in c.decks.iter_mut() {
                        if d.dimmed {
                            self.send_brightness(d);
                        }
                        d.last_active = Instant::now();
                    }
                }
                drop(c);
                if lan_changed {
                    self.lan_restart.notify_one();
                }
                if sources_changed {
                    self.sources_restart.notify_one();
                }
                IpcResponse::Ok
            }
        }
    }

    /// Restore a backup and reload everything from disk. Runs on a blocking
    /// thread; holds the core lock so nothing else writes meanwhile.
    fn restore_from(
        &self,
        path: &std::path::Path,
        allow_commands: bool,
    ) -> Result<(BackupInfo, PathBuf), ConfigError> {
        let b = backup::read(path)?;
        if b.manifest.single_profile {
            // Refused before the safety backup, so nothing is left behind.
            return Err(ConfigError::Invalid(
                "this is a one-profile export, not a full backup: import it as a profile instead"
                    .into(),
            ));
        }
        let info = backup_info(path, &b, &b.manifest);
        if !info.commands.is_empty() && !allow_commands {
            // Also before the safety backup.
            return Err(ConfigError::Invalid(format!(
                "this backup runs commands on this machine every few seconds ({}); \
                 restore it only if you trust it, agreeing to the commands \
                 (streamdeck-cli restore --allow-commands)",
                info.commands.join("; ")
            )));
        }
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
        let tokens = TokenStore::load(c.paths.tokens_file())?;
        let lan_changed = settings.lan != c.settings.lan;
        // Each deck goes to the profile the backup gives it (or the default one).
        let mut profiles = Vec::new();
        for d in &c.decks {
            let name = settings
                .decks
                .get(&d.id)
                .map(|s| s.profile.clone())
                .unwrap_or_else(|| settings.active_profile.clone());
            profiles.push(c.profiles.load_or_create(&name)?);
        }
        // Decks the backup remembers that we haven't seen this run.
        let mut extra = Vec::new();
        for (id, ds) in &settings.decks {
            if !c.decks.iter().any(|d| &d.id == id) {
                extra.push(DeckState::new(
                    id.clone(),
                    kind_of(ds),
                    c.profiles.load_or_create(&ds.profile)?,
                ));
            }
        }
        c.settings = settings;
        c.reload_looks();
        c.tokens = tokens;
        for (d, p) in c.decks.iter_mut().zip(profiles) {
            d.profile = p;
            d.sent.iter_mut().for_each(|s| *s = None);
            self.send_brightness(d);
        }
        c.decks.extend(extra);
        c.decks.sort_by(|a, b| a.id.cmp(&b.id));
        drop(c);
        self.refresh.notify_one();
        if lan_changed {
            self.lan_restart.notify_one();
        }
        self.sources_restart.notify_one();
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
        commands: b
            .settings
            .iter()
            .flat_map(|s| &s.sources)
            .filter_map(|s| match &s.kind {
                sd_proto::SourceKind::Command { argv, shell, .. } => Some(format!(
                    "{}: {}{}",
                    s.tile,
                    sd_proto::cmdline::join_command_line(argv),
                    if *shell { " (in a shell)" } else { "" }
                )),
                _ => None,
            })
            .collect(),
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

/// Sources as settings may hold them: the shape, and the clock formats.
pub fn check_sources(sources: &[sd_proto::Source]) -> Result<(), String> {
    sd_proto::source::validate_sources(sources).map_err(|e| e.to_string())?;
    for s in sources {
        if let sd_proto::SourceKind::Clock { time, date } = &s.kind {
            for f in [time, date].into_iter().flatten() {
                crate::sources::check_time_format(f)
                    .map_err(|e| format!("source for {}: {e}", s.tile))?;
            }
        }
    }
    Ok(())
}
