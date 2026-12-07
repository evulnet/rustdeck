//! Local IPC between the daemon and the GUI/CLI: one JSON object per line,
//! request then response. Full config power, so it is never exposed on the LAN.

use serde::{Deserialize, Serialize};

use crate::api::TokenInfo;
use crate::AssetId;
use crate::{Profile, ProfileName, TileId, TileState};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Status,
    ListProfiles,
    /// `None` = the active profile.
    GetProfile {
        name: Option<ProfileName>,
    },
    /// Create or replace; hot-applied if it is the active profile.
    PutProfile {
        profile: Profile,
    },
    DeleteProfile {
        name: ProfileName,
    },
    SwitchProfile {
        name: ProfileName,
    },
    /// Sets and persists the active profile's brightness.
    SetBrightness {
        percent: u8,
    },
    /// Store image bytes (PNG/JPEG/GIF, sniffed) in the asset store. A GIF over
    /// the key-animation limits gets [`IpcResponse::GifOverLimit`] instead.
    PutAsset {
        data_b64: String,
    },
    /// Trim a GIF to frames `start..end` (shrunk to fit), then store it.
    PutAssetTrimmed {
        data_b64: String,
        start: usize,
        end: usize,
    },
    GetAsset {
        id: AssetId,
    },
    ListTokens,
    CreateToken {
        label: String,
        scopes: Vec<String>,
    },
    RevokeToken {
        label: String,
    },
    /// Same effect as a LAN push, for previewing live tiles locally.
    SimulatePush {
        id: TileId,
        state: TileState,
    },
    /// Run a key's press action once (the GUI's "Test action" button).
    TestAction {
        key: u8,
    },
    /// PNG previews of what each key currently shows (first frame for GIFs).
    Previews,
    /// Every frame of one key's preview (for keys whose preview is animated).
    KeyFrames {
        key: u8,
    },
    /// Write a backup zip to `path` (absolute; the daemon's view of the disk).
    Backup {
        path: std::path::PathBuf,
        include_tokens: bool,
    },
    /// Read and validate a backup without changing anything.
    InspectBackup {
        path: std::path::PathBuf,
    },
    /// Replace the current config with a backup (after saving a safety backup).
    Restore {
        path: std::path::PathBuf,
        /// A backup with command sources (programs the daemon runs every few
        /// seconds, with no button press) is refused unless this is set: the
        /// user has seen [`BackupInfo::commands`] and agreed.
        #[serde(default)]
        allow_commands: bool,
    },
    /// Every look in the library (built-ins and `<config>/looks`).
    ListLooks,
    /// Save a look to the library (replacing one of that name).
    PutLook {
        name: String,
        look: crate::Look,
    },
    /// Delete a library look file (a built-in of that name comes back).
    DeleteLook {
        name: String,
    },
    /// The full current state of live tile `id`, if anything was pushed.
    GetLiveState {
        id: TileId,
    },
    /// Move key `from`'s tile to key `to` in profile `profile`; whatever was
    /// on `to` goes to `from` (a swap; moving onto an empty key just moves).
    /// A toggle key's current state moves with it.
    MoveKey {
        profile: ProfileName,
        from: u8,
        to: u8,
    },
    /// Write one profile and the images it uses to `path` (a profile export).
    ExportProfile {
        name: ProfileName,
        path: std::path::PathBuf,
    },
    /// Add the profile from a profile export. `name` renames it; without it,
    /// a name already taken gets `-2`, `-3`… unless `replace` is set.
    ImportProfile {
        path: std::path::PathBuf,
        #[serde(default)]
        name: Option<ProfileName>,
        #[serde(default)]
        replace: bool,
    },
    GetSettings,
    PutSettings {
        settings: DaemonSettings,
    },
    /// Every deck the daemon knows: attached now, or remembered from before.
    ListDecks,
    /// Every live tile id: pushed to the daemon (on a key or not) or on a
    /// key of some deck's profile, with the last push and who sent it.
    ListLive,
    /// Give a deck a name (`None` clears it). `deck` is an id or a name.
    RenameDeck {
        deck: String,
        name: Option<String>,
    },
    /// Forget an unplugged deck's settings (which profile it shows, its name).
    ForgetDeck {
        deck: String,
    },
    /// The focused app and the ones focused lately, for writing app rules.
    GetFocus,
    /// Act as if `app` just got the focus (to try the rules, and for tests).
    SimulateFocus {
        app: String,
    },
    /// Run `request` against one deck (id or name) instead of the default
    /// one. Affects requests about "the" deck: status, previews, key frames,
    /// test action, the active profile (get, switch, brightness) and which
    /// key count a profile is checked against.
    ForDeck {
        deck: String,
        request: Box<IpcRequest>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok,
    Error {
        message: String,
    },
    Status {
        status: DaemonStatus,
    },
    Profiles {
        names: Vec<ProfileName>,
        active: ProfileName,
    },
    Profile {
        profile: Profile,
    },
    Asset {
        id: AssetId,
    },
    /// The GIF was not stored: it exceeds the limits. Offer to trim it to the
    /// suggested loop (then send `PutAssetTrimmed`).
    GifOverLimit {
        limit: GifLimit,
    },
    AssetData {
        data_b64: String,
    },
    Tokens {
        tokens: Vec<TokenInfo>,
    },
    /// The only time a token's plaintext leaves the daemon.
    TokenCreated {
        token: String,
        info: TokenInfo,
    },
    ActionResult {
        outcome: ActionOutcome,
    },
    Previews {
        keys: Vec<Option<String>>,
        /// Frames per key (more than one: animated; fetch with `KeyFrames`).
        #[serde(default)]
        frame_counts: Vec<u32>,
    },
    KeyFrames {
        key: u8,
        frames: Vec<PreviewFrame>,
    },
    Settings {
        settings: DaemonSettings,
    },
    BackupInfo {
        info: BackupInfo,
    },
    Restored {
        info: BackupInfo,
        /// What was there before, saved first in case the restore was a mistake.
        safety_backup: std::path::PathBuf,
    },
    Decks {
        decks: Vec<DeckInfo>,
    },
    Live {
        tiles: Vec<LiveInfo>,
    },
    /// A profile was imported under this name.
    Imported {
        name: ProfileName,
    },
    Looks {
        looks: std::collections::BTreeMap<String, crate::Look>,
        /// Names that are built in (deleting a file of that name restores it).
        builtin: Vec<String>,
        /// Look files that didn't load, and why.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        problems: Vec<String>,
    },
    LiveState {
        state: Option<TileState>,
        /// Its recent numeric readings, for graphs.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        history: crate::state::History,
    },
    Focus {
        /// Whether this system can tell which app has the focus (Windows,
        /// Linux on X11).
        supported: bool,
        current: Option<String>,
        /// Apps that had the focus since the daemon started, most recent first.
        recent: Vec<String>,
    },
}

/// A live tile id, as `ListLive` reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveInfo {
    pub id: crate::TileId,
    /// The last push, if any since the daemon started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LivePush>,
    /// Where it's shown: one entry per deck and key.
    #[serde(default)]
    pub keys: Vec<LiveKey>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LivePush {
    pub secs_ago: u64,
    /// The token's label, or "simulator" for the GUI's simulated pushes.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<crate::StateValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Older than its tile's `stale_after_secs`, or restored from before the
    /// daemon restarted and not pushed since.
    #[serde(default)]
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveKey {
    /// The deck's label (its name, or model and serial tail).
    pub deck: String,
    pub key: u8,
}

/// One deck, attached or remembered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeckInfo {
    /// Hardware id: the USB serial number (or, without one, the device path).
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Product name, e.g. "Stream Deck MK.2".
    pub model: String,
    pub rows: u8,
    pub cols: u8,
    pub connected: bool,
    pub profile: ProfileName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware: Option<String>,
}

impl DeckInfo {
    /// The name if set, else the model and the end of the id.
    pub fn label(&self) -> String {
        match &self.name {
            Some(n) => n.clone(),
            None => {
                let tail: String = self
                    .id
                    .chars()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                format!("{} …{tail}", self.model)
            }
        }
    }
}

/// What a backup holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupInfo {
    pub path: std::path::PathBuf,
    pub version: String,
    pub created_unix: u64,
    pub profiles: Vec<ProfileName>,
    pub assets: usize,
    pub tokens: bool,
    /// Images some profile used that were already missing when it was made.
    pub missing_assets: usize,
    /// The LAN listener the backup's settings use (`None`: no settings in it).
    pub lan_listen: Option<String>,
    pub lan_enabled: Option<bool>,
    /// Its command sources, as `tile: command line`. Restoring starts them.
    #[serde(default)]
    pub commands: Vec<String>,
}

/// One frame of an animated key preview: a PNG (as the GUI shows it, not
/// rotated for the device) and how long it stays up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewFrame {
    pub png_b64: String,
    pub delay_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GifLimit {
    pub frames: usize,
    pub bytes: usize,
    pub max_frames: usize,
    pub max_bytes: usize,
    pub suggested_start: usize,
    pub suggested_end: usize,
    /// 0..=1; how invisible the suggested loop's wrap is.
    pub similarity: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub version: String,
    /// The deck this status is about (the default one unless asked via `ForDeck`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck: Option<String>,
    /// Every known deck.
    #[serde(default)]
    pub decks: Vec<DeckInfo>,
    pub device: Option<DeviceStatus>,
    pub rows: u8,
    pub cols: u8,
    pub active_profile: ProfileName,
    pub uptime_secs: u64,
    /// Where the LAN API is listening, if enabled.
    pub lan_listen: Option<String>,
    /// It serves HTTPS.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lan_tls: bool,
    /// The self-signed certificate's public key pin, as curl's
    /// `--pinnedpubkey` takes it (`sha256//…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_tls_pin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceStatus {
    pub model: String,
    pub key_count: u8,
    pub firmware: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionOutcome {
    pub ok: bool,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    pub duration_ms: u64,
}

/// Daemon-wide settings (`settings.toml`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DaemonSettings {
    /// The profile a deck seen for the first time starts on (and the one shown
    /// before any deck has been seen).
    #[serde(default)]
    pub active_profile: ProfileName,
    #[serde(default)]
    pub lan: LanSettings,
    /// Per deck, by hardware id: what goes on which deck.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub decks: std::collections::BTreeMap<String, DeckSettings>,
    #[serde(default)]
    pub idle: IdleSettings,
    /// Built-in data sources feeding live tiles (`[[sources]]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<crate::Source>,
    /// Switch profiles by the app that has the focus (`[focus]`).
    #[serde(default, skip_serializing_if = "crate::focus::FocusSettings::is_empty")]
    pub focus: crate::focus::FocusSettings,
}

/// Dim decks nobody has pressed for a while, and later put them to sleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdleSettings {
    /// Dim a deck after this many seconds without a key press; `None` = never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dim_after_secs: Option<u32>,
    /// Brightness (percent) while dimmed.
    #[serde(default = "default_dim_to")]
    pub dim_to: u8,
    /// Put a deck to sleep (screen off, animations paused) after this many
    /// seconds without a key press; 0 = never. At least `dim_after_secs`.
    /// Default: 2 hours.
    #[serde(default = "default_sleep_after")]
    pub sleep_after_secs: u32,
}

fn default_dim_to() -> u8 {
    10
}

fn default_sleep_after() -> u32 {
    DEFAULT_SLEEP_AFTER_SECS
}

impl Default for IdleSettings {
    fn default() -> Self {
        IdleSettings {
            dim_after_secs: None,
            dim_to: default_dim_to(),
            sleep_after_secs: default_sleep_after(),
        }
    }
}

pub const MIN_DIM_AFTER_SECS: u32 = 5;
pub const MAX_DIM_AFTER_SECS: u32 = 86_400;
pub const DEFAULT_SLEEP_AFTER_SECS: u32 = 7_200;
pub const MAX_SLEEP_AFTER_SECS: u32 = 7 * 86_400;

impl IdleSettings {
    /// These settings with `dim_after_secs` = `after`, if valid.
    pub fn with_after(self, after: Option<u32>) -> Result<IdleSettings, String> {
        let s = IdleSettings {
            dim_after_secs: after,
            ..self
        };
        s.validate().map(|_| s)
    }

    /// Whether decks go to sleep at all.
    pub fn sleeps(&self) -> Option<u32> {
        (self.sleep_after_secs > 0).then_some(self.sleep_after_secs)
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(s) = self.dim_after_secs {
            if !(MIN_DIM_AFTER_SECS..=MAX_DIM_AFTER_SECS).contains(&s) {
                return Err(format!(
                    "dim after: {MIN_DIM_AFTER_SECS} s to {} h",
                    MAX_DIM_AFTER_SECS / 3600
                ));
            }
        }
        if self.dim_to > 100 {
            return Err("dim to: 0..=100 %".into());
        }
        if let Some(s) = self.sleeps() {
            if !(MIN_DIM_AFTER_SECS..=MAX_SLEEP_AFTER_SECS).contains(&s) {
                return Err(format!(
                    "sleep after: {MIN_DIM_AFTER_SECS} s to {} days, or never",
                    MAX_SLEEP_AFTER_SECS / 86_400
                ));
            }
            if let Some(d) = self.dim_after_secs {
                if s < d {
                    return Err(format!(
                        "sleep after ({s} s) can't be sooner than dim after ({d} s): \
                         make it longer, or never"
                    ));
                }
            }
        }
        Ok(())
    }

    /// These settings with sleep no sooner than dimming: a settings file from
    /// before sleep existed (default 2 h) may dim later than that.
    pub fn normalized(mut self) -> IdleSettings {
        if let (Some(s), Some(d)) = (self.sleeps(), self.dim_after_secs) {
            if s < d {
                self.sleep_after_secs = d;
            }
        }
        self
    }
}

/// What the daemon remembers about one deck.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeckSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The profile this deck shows.
    pub profile: ProfileName,
    /// Model slug (`mk2`, `xl`, `mini`) last seen, so an unplugged deck still
    /// has a layout to edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

pub const MAX_DECK_NAME_CHARS: usize = 40;

/// A deck name: non-empty after trimming, short, one line.
pub fn validate_deck_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("deck name is empty".into());
    }
    if n.chars().count() > MAX_DECK_NAME_CHARS {
        return Err(format!(
            "deck name longer than {MAX_DECK_NAME_CHARS} characters"
        ));
    }
    if n.chars().any(char::is_control) {
        return Err("deck name has control characters".into());
    }
    Ok(n.to_string())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LanSettings {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Loopback by default. Binding wider is the user's explicit choice.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Addresses or CIDR ranges (`192.0.2.45`, `192.0.2.0/24`, `fd00::/8`)
    /// allowed to call the LAN API. Empty = anyone who can reach the
    /// listener. Loopback is always allowed. Checked before the token.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Serve HTTPS. Plain HTTP is still answered from this machine (the
    /// CLI), never from others. Without `tls_cert`/`tls_key`, a self-signed
    /// certificate is made on first use; clients pin it (`tls_pin`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tls: bool,
    /// Your own certificate chain and key (PEM files), instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_cert: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_key: Option<std::path::PathBuf>,
}

impl LanSettings {
    /// `allow`, parsed; the first bad entry is an error.
    pub fn allow_nets(&self) -> Result<Vec<AllowNet>, String> {
        self.allow.iter().map(|s| AllowNet::parse(s)).collect()
    }
}

/// One `lan.allow` entry: an address and prefix length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllowNet {
    pub addr: std::net::IpAddr,
    pub prefix: u8,
}

impl AllowNet {
    pub fn parse(s: &str) -> Result<AllowNet, String> {
        let s = s.trim();
        let bad = || format!("bad allow entry {s:?} (want an IP or CIDR, e.g. 192.0.2.0/24)");
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: std::net::IpAddr = a.parse().map_err(|_| bad())?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            None => max,
            Some(p) => p.parse::<u8>().ok().filter(|p| *p <= max).ok_or_else(bad)?,
        };
        Ok(AllowNet { addr, prefix })
    }

    pub fn contains(&self, ip: std::net::IpAddr) -> bool {
        use std::net::IpAddr;
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            v4 => v4,
        };
        let (a, b, bits) = match (self.addr, ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) => (
                u128::from(u32::from(a)) << 96,
                u128::from(u32::from(b)) << 96,
                self.prefix,
            ),
            (IpAddr::V6(a), IpAddr::V6(b)) => (u128::from(a), u128::from(b), self.prefix),
            _ => return false,
        };
        if bits == 0 {
            return true;
        }
        let mask = u128::MAX << (128 - u32::from(bits));
        a & mask == b & mask
    }
}

/// Whether `ip` may call the LAN API under `allow` (empty = everyone).
pub fn lan_allows(allow: &[AllowNet], ip: std::net::IpAddr) -> bool {
    let local = match ip {
        std::net::IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map_or(ip.is_loopback(), |v4| v4.is_loopback()),
        _ => ip.is_loopback(),
    };
    allow.is_empty() || local || allow.iter().any(|n| n.contains(ip))
}

fn yes() -> bool {
    true
}

fn default_listen() -> String {
    format!("127.0.0.1:{}", crate::DEFAULT_LAN_PORT)
}

impl Default for LanSettings {
    fn default() -> Self {
        LanSettings {
            enabled: true,
            listen: default_listen(),
            allow: Vec::new(),
            tls: false,
            tls_cert: None,
            tls_key: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_list_matches_addresses_and_ranges() {
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        let nets = |v: &[&str]| {
            v.iter()
                .map(|s| AllowNet::parse(s).unwrap())
                .collect::<Vec<_>>()
        };
        let one = nets(&["192.0.2.45"]);
        assert!(lan_allows(&one, ip("192.0.2.45")));
        assert!(!lan_allows(&one, ip("192.0.2.46")));
        assert!(lan_allows(&one, ip("127.0.0.1")), "loopback always");
        assert!(lan_allows(&one, ip("::ffff:192.0.2.45")), "v4-mapped");
        let range = nets(&["192.0.2.0/24", "fd00::/8"]);
        assert!(lan_allows(&range, ip("192.0.2.200")));
        assert!(!lan_allows(&range, ip("192.0.3.1")));
        assert!(lan_allows(&range, ip("fd12::1")));
        assert!(!lan_allows(&range, ip("fe80::1")));
        assert!(lan_allows(&[], ip("203.0.113.9")), "empty = anyone");
        assert!(lan_allows(&nets(&["0.0.0.0/0"]), ip("8.8.8.8")));
        for bad in ["192.0.2", "192.0.2.0/33", "nas", "::/129", ""] {
            assert!(AllowNet::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn wire_format_is_tagged() {
        let r = IpcRequest::SetBrightness { percent: 40 };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"op":"set_brightness","percent":40}"#
        );
        let back: IpcRequest = serde_json::from_str(r#"{"op":"status"}"#).unwrap();
        assert_eq!(back, IpcRequest::Status);
        let e = IpcResponse::Error {
            message: "x".into(),
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"type":"error","message":"x"}"#
        );
    }

    #[test]
    fn sleep_defaults_to_two_hours_and_never_comes_before_dimming() {
        let i = IdleSettings::default();
        assert_eq!(i.sleeps(), Some(7_200));
        assert!(i.validate().is_ok());
        let dims_at = |d: u32, s: u32| IdleSettings {
            dim_after_secs: Some(d),
            sleep_after_secs: s,
            ..IdleSettings::default()
        };
        assert!(dims_at(3600, 7200).validate().is_ok());
        assert!(
            dims_at(3600, 3600).validate().is_ok(),
            "the same time: straight to sleep"
        );
        assert!(dims_at(3600, 1800).validate().is_err());
        assert!(dims_at(86_400, 0).validate().is_ok(), "never sleeps");
        assert!(dims_at(60, MAX_SLEEP_AFTER_SECS + 1).validate().is_err());
        // An old settings file (no sleep) that dims after 3 h: sleep moves to 3 h.
        let old: DaemonSettings = toml::from_str("[idle]\ndim_after_secs = 10800\n").unwrap();
        assert_eq!(old.idle.sleep_after_secs, 7_200, "the default");
        assert_eq!(old.idle.normalized().sleep_after_secs, 10_800);
        assert!(old.idle.normalized().validate().is_ok());
        // Never survives a round trip (it isn't the default).
        let mut s = DaemonSettings::default();
        s.idle.sleep_after_secs = 0;
        let back: DaemonSettings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.idle.sleeps(), None);
    }

    #[test]
    fn default_settings_bind_loopback() {
        let s: DaemonSettings = toml::from_str("").unwrap();
        assert_eq!(s.lan.listen, "127.0.0.1:20520");
        assert!(s.lan.enabled);
        assert_eq!(s.active_profile.as_str(), "default");
    }
}
