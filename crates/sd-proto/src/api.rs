//! LAN API payloads and token metadata.

use serde::{Deserialize, Serialize};

use crate::TileId;

/// `GET /api/v1/status` (no token needed, so nothing sensitive).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LanStatus {
    pub version: String,
    pub device_connected: bool,
    pub key_count: u8,
    pub uptime_secs: u64,
}

/// One entry of `GET /api/v1/tiles`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveTileInfo {
    pub id: TileId,
    pub key: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

/// Token metadata as shown to users. The secret is never stored or returned
/// after creation; only its SHA-256 lives on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenInfo {
    pub label: String,
    /// Tile-id patterns: exact (`nas.disk`), prefix (`nas.*`) or `*`.
    pub scopes: Vec<String>,
    /// Unix seconds.
    pub created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<u64>,
}

impl TokenInfo {
    pub fn allows(&self, id: &TileId) -> bool {
        self.scopes.iter().any(|p| scope_matches(p, id.as_str()))
    }
}

/// `*` matches all; `a.*` matches ids starting with `a.`; else exact match.
pub fn scope_matches(pattern: &str, id: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    match pattern.strip_suffix('*') {
        Some(prefix) => prefix.ends_with('.') && id.starts_with(prefix) && id.len() > prefix.len(),
        None => pattern == id,
    }
}

/// A scope pattern is a tile id, `<tile-id-prefix>.*`, or `*`.
pub fn valid_scope(pattern: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let body = pattern.strip_suffix(".*").unwrap_or(pattern);
    TileId::new(body).is_ok()
}

pub fn valid_token_label(label: &str) -> bool {
    (1..=64).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes() {
        assert!(scope_matches("*", "anything"));
        assert!(scope_matches("nas.*", "nas.disk"));
        assert!(!scope_matches("nas.*", "nas."));
        assert!(!scope_matches("nas.*", "nasty.disk"));
        assert!(!scope_matches("nas.*", "nas"));
        assert!(scope_matches("nas.disk", "nas.disk"));
        assert!(!scope_matches("nas.disk", "nas.disk2"));
        assert!(
            !scope_matches("na*", "nas"),
            "bare prefix globs are not supported"
        );
    }

    #[test]
    fn scope_and_label_validation() {
        for ok in ["*", "nas.*", "nas.disk", "a"] {
            assert!(valid_scope(ok), "{ok}");
        }
        for bad in ["", "**", "na*", "a/b", ".*"] {
            assert!(!valid_scope(bad), "{bad}");
        }
        assert!(valid_token_label("nas-backup"));
        assert!(!valid_token_label("has space"));
    }
}
