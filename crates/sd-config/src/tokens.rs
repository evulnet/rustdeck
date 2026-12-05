//! `tokens.json`: LAN API tokens, stored only as SHA-256 hashes.
//!
//! Plaintext format: `sd1_` + 64 hex chars (32 random bytes). It is returned
//! once by [`TokenStore::create`] and never stored.

use std::path::PathBuf;

use sd_proto::api::{valid_scope, valid_token_label, TokenInfo};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::atomic::write_atomic_private;
use crate::{hex, ConfigError, Result};

pub const TOKEN_PREFIX: &str = "sd1_";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    info: TokenInfo,
    sha256: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    tokens: Vec<Entry>,
}

pub struct TokenStore {
    path: PathBuf,
    entries: Vec<(TokenInfo, [u8; 32])>,
    dirty: bool,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Compare without an early exit, so timing doesn't reveal the matching prefix.
fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    std::hint::black_box(diff) == 0
}

fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Check a `tokens.json` (e.g. from a backup) without loading it as a store.
pub fn validate_file(bytes: &[u8]) -> Result<usize> {
    let file: File =
        serde_json::from_slice(bytes).map_err(|e| ConfigError::Parse(format!("tokens: {e}")))?;
    for e in &file.tokens {
        parse_hex32(&e.sha256)
            .ok_or_else(|| ConfigError::Parse(format!("token {:?}: bad sha256", e.info.label)))?;
    }
    Ok(file.tokens.len())
}

impl TokenStore {
    pub fn load(path: impl Into<PathBuf>) -> Result<TokenStore> {
        let path = path.into();
        let file: File = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| ConfigError::Parse(format!("{}: {e}", path.display())))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => File::default(),
            Err(e) => return Err(e.into()),
        };
        let mut entries = Vec::new();
        for e in file.tokens {
            let h = parse_hex32(&e.sha256).ok_or_else(|| {
                ConfigError::Parse(format!("token {:?}: bad sha256", e.info.label))
            })?;
            entries.push((e.info, h));
        }
        Ok(TokenStore {
            path,
            entries,
            dirty: false,
        })
    }

    pub fn list(&self) -> Vec<TokenInfo> {
        self.entries.iter().map(|(i, _)| i.clone()).collect()
    }

    /// Create a token; returns the plaintext (show it once) and its metadata.
    pub fn create(&mut self, label: &str, scopes: Vec<String>) -> Result<(String, TokenInfo)> {
        if !valid_token_label(label) {
            return Err(ConfigError::Invalid(
                "label must be 1-64 of [A-Za-z0-9._-]".into(),
            ));
        }
        if self.entries.iter().any(|(i, _)| i.label == label) {
            return Err(ConfigError::Invalid(format!(
                "a token labelled {label:?} already exists"
            )));
        }
        if scopes.is_empty() {
            return Err(ConfigError::Invalid(
                "at least one scope is required (e.g. nas.* or *)".into(),
            ));
        }
        if let Some(bad) = scopes.iter().find(|s| !valid_scope(s)) {
            return Err(ConfigError::Invalid(format!(
                "bad scope {bad:?}: use a tile id, prefix.* or *"
            )));
        }
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw)
            .map_err(|e| ConfigError::Io(std::io::Error::other(e.to_string())))?;
        let token = format!("{TOKEN_PREFIX}{}", hex(&raw));
        let info = TokenInfo {
            label: label.to_string(),
            scopes,
            created: now(),
            last_used: None,
        };
        self.entries.push((info.clone(), digest(&token)));
        self.save()?;
        Ok((token, info))
    }

    pub fn revoke(&mut self, label: &str) -> Result<()> {
        let before = self.entries.len();
        self.entries.retain(|(i, _)| i.label != label);
        if self.entries.len() == before {
            return Err(ConfigError::NotFound(format!("token {label:?}")));
        }
        self.save()
    }

    /// Check a presented token. Every entry is compared (no early exit).
    /// Marks `last_used` in memory; persist it with [`TokenStore::flush`].
    pub fn verify(&mut self, presented: &str) -> Option<TokenInfo> {
        let d = digest(presented);
        let mut found = None;
        for (idx, (_, h)) in self.entries.iter().enumerate() {
            if ct_eq(h, &d) {
                found = Some(idx);
            }
        }
        let idx = found?;
        self.entries[idx].0.last_used = Some(now());
        self.dirty = true;
        Some(self.entries[idx].0.clone())
    }

    /// Write `last_used` updates if any are pending.
    pub fn flush(&mut self) -> Result<()> {
        if self.dirty {
            self.save()?;
        }
        Ok(())
    }

    fn save(&mut self) -> Result<()> {
        let file = File {
            tokens: self
                .entries
                .iter()
                .map(|(i, h)| Entry {
                    info: i.clone(),
                    sha256: hex(h),
                })
                .collect(),
        };
        let bytes =
            serde_json::to_vec_pretty(&file).map_err(|e| ConfigError::Parse(e.to_string()))?;
        write_atomic_private(&self.path, &bytes)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, TokenStore) {
        let d = tempfile::tempdir().unwrap();
        let s = TokenStore::load(d.path().join("tokens.json")).unwrap();
        (d, s)
    }

    #[test]
    fn create_verify_revoke() {
        let (d, mut s) = store();
        let (tok, info) = s.create("nas", vec!["nas.*".into()]).unwrap();
        assert!(tok.starts_with("sd1_") && tok.len() == 4 + 64);
        assert_eq!(s.verify(&tok).unwrap().label, "nas");
        assert!(s.verify("sd1_wrong").is_none());
        assert!(info.last_used.is_none());

        // Persisted, reloadable, and the plaintext is nowhere on disk.
        let disk = std::fs::read_to_string(d.path().join("tokens.json")).unwrap();
        assert!(!disk.contains(&tok[4..]));
        let mut s2 = TokenStore::load(d.path().join("tokens.json")).unwrap();
        assert!(s2.verify(&tok).is_some());

        s2.revoke("nas").unwrap();
        assert!(s2.verify(&tok).is_none());
        assert!(s2.revoke("nas").is_err());
    }

    #[test]
    fn last_used_flushes() {
        let (d, mut s) = store();
        let (tok, _) = s.create("a", vec!["*".into()]).unwrap();
        s.verify(&tok).unwrap();
        s.flush().unwrap();
        let s2 = TokenStore::load(d.path().join("tokens.json")).unwrap();
        assert!(s2.list()[0].last_used.is_some());
    }

    #[test]
    fn rejects_bad_create() {
        let (_d, mut s) = store();
        assert!(s.create("has space", vec!["*".into()]).is_err());
        assert!(s.create("x", vec![]).is_err());
        assert!(s.create("x", vec!["na*".into()]).is_err());
        s.create("x", vec!["*".into()]).unwrap();
        assert!(s.create("x", vec!["*".into()]).is_err(), "duplicate label");
    }

    #[test]
    fn tokens_are_unique() {
        let (_d, mut s) = store();
        let (a, _) = s.create("a", vec!["*".into()]).unwrap();
        let (b, _) = s.create("b", vec!["*".into()]).unwrap();
        assert_ne!(a, b);
    }

    #[cfg(unix)]
    #[test]
    fn file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (d, mut s) = store();
        s.create("a", vec!["*".into()]).unwrap();
        let m = std::fs::metadata(d.path().join("tokens.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o777, 0o600);
    }
}
