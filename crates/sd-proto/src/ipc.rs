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
    },
    GetSettings,
    PutSettings {
        settings: DaemonSettings,
    },
    /// Every deck the daemon knows: attached now, or remembered from before.
    ListDecks,
    /// Give a deck a name (`None` clears it). `deck` is an id or a name.
    RenameDeck {
        deck: String,
        name: Option<String>,
    },
    /// Forget an unplugged deck's settings (which profile it shows, its name).
    ForgetDeck {
        deck: String,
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn default_settings_bind_loopback() {
        let s: DaemonSettings = toml::from_str("").unwrap();
        assert_eq!(s.lan.listen, "127.0.0.1:20520");
        assert!(s.lan.enabled);
        assert_eq!(s.active_profile.as_str(), "default");
    }
}
