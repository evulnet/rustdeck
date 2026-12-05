//! Content-addressed image store: `assets/<sha256>.<ext>`. Identical uploads
//! dedupe; ids are validated so they can never escape the directory.

use std::path::PathBuf;

use sd_proto::AssetId;
use sha2::{Digest, Sha256};

use crate::atomic::write_atomic;
use crate::{hex, ConfigError, Result};

/// Upper bound for any stored asset. GIF-specific limits (frames, size) are
/// enforced by `sd-render` before upload.
pub const MAX_ASSET_BYTES: usize = 16 * 1024 * 1024;

pub struct AssetStore {
    dir: PathBuf,
}

/// Same check as `sd_render::svg::looks_like_svg` (sd-config doesn't depend on
/// the renderer); the renderer then parses it properly.
fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let text = match std::str::from_utf8(head) {
        Ok(t) => t,
        Err(e) => std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or(""),
    };
    let t = text.trim_start_matches('\u{feff}').trim_start();
    (t.starts_with("<svg") || t.starts_with("<?xml") || t.starts_with("<!--"))
        && text.contains("<svg")
}

/// Image container, from magic bytes.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if looks_like_svg(bytes) {
        Some("svg")
    } else {
        None
    }
}

/// The id an asset with these bytes is stored under.
pub fn id_for(bytes: &[u8]) -> Result<AssetId> {
    let ext =
        sniff(bytes).ok_or_else(|| ConfigError::Invalid("not a PNG, JPEG, GIF or SVG".into()))?;
    AssetId::new(format!("{}.{ext}", hex(&Sha256::digest(bytes))))
        .map_err(|e| ConfigError::Invalid(e.to_string()))
}

impl AssetStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        AssetStore { dir: dir.into() }
    }

    pub fn path(&self, id: &AssetId) -> PathBuf {
        self.dir.join(id.as_str())
    }

    pub fn put(&self, bytes: &[u8]) -> Result<AssetId> {
        if bytes.len() > MAX_ASSET_BYTES {
            return Err(ConfigError::Invalid(format!(
                "asset larger than {MAX_ASSET_BYTES} bytes"
            )));
        }
        let id = id_for(bytes)?;
        let path = self.path(&id);
        if !path.is_file() {
            write_atomic(&path, bytes)?;
        }
        Ok(id)
    }

    pub fn get(&self, id: &AssetId) -> Result<Vec<u8>> {
        std::fs::read(self.path(id)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ConfigError::NotFound(format!("asset {id}")),
            _ => e.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00";

    #[test]
    fn put_is_content_addressed_and_dedupes() {
        let d = tempfile::tempdir().unwrap();
        let s = AssetStore::new(d.path());
        let a = s.put(GIF).unwrap();
        let b = s.put(GIF).unwrap();
        assert_eq!(a, b);
        assert!(a.is_gif());
        assert!(a.as_str().starts_with(&hex(&Sha256::digest(GIF))));
        assert_eq!(s.get(&a).unwrap(), GIF);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn rejects_non_images_and_oversize() {
        let d = tempfile::tempdir().unwrap();
        let s = AssetStore::new(d.path());
        assert!(s.put(b"#!/bin/sh\nrm -rf /").is_err());
        let mut big = b"GIF89a".to_vec();
        big.resize(MAX_ASSET_BYTES + 1, 0);
        assert!(s.put(&big).is_err());
    }

    #[test]
    fn sniffs_formats() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(sniff(b"GIF87a"), Some("gif"));
        assert_eq!(sniff(b"BM"), None);
    }
}
