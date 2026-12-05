//! `settings.toml`: daemon-wide settings.

use std::path::Path;

use sd_proto::ipc::DaemonSettings;

use crate::atomic::write_atomic;
use crate::{ConfigError, Result};

pub fn load(path: &Path) -> Result<DaemonSettings> {
    match std::fs::read_to_string(path) {
        Ok(t) => {
            toml::from_str(&t).map_err(|e| ConfigError::Parse(format!("{}: {e}", path.display())))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DaemonSettings::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn parse(text: &str) -> Result<DaemonSettings> {
    toml::from_str(text).map_err(|e| ConfigError::Parse(format!("settings: {e}")))
}

pub fn save(path: &Path, s: &DaemonSettings) -> Result<()> {
    let text = toml::to_string_pretty(s).map_err(|e| ConfigError::Parse(e.to_string()))?;
    write_atomic(path, text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_defaults_and_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.toml");
        let mut s = load(&p).unwrap();
        assert_eq!(s, DaemonSettings::default());
        s.lan.enabled = false;
        save(&p, &s).unwrap();
        assert_eq!(load(&p).unwrap(), s);
    }
}
