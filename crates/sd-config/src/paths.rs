//! Per-OS locations. `RUSTDECK_HOME=<dir>` puts everything under one directory
//! (tests, a second instance, portable installs).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Profiles, settings, tokens.
    pub config: PathBuf,
    /// Asset store.
    pub data: PathBuf,
    /// IPC socket / endpoint file.
    pub runtime: PathBuf,
}

impl Paths {
    /// Everything under one root.
    pub fn under(root: impl AsRef<Path>) -> Paths {
        let r = root.as_ref();
        Paths {
            config: r.join("config"),
            data: r.join("data"),
            runtime: r.join("run"),
        }
    }

    /// The current user's default locations.
    pub fn from_env() -> Paths {
        if let Some(h) = std::env::var_os("RUSTDECK_HOME") {
            return Paths::under(h);
        }
        Self::platform_default()
    }

    #[cfg(target_os = "windows")]
    fn platform_default() -> Paths {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let roaming = env("APPDATA").unwrap_or_else(|| PathBuf::from("."));
        let local = env("LOCALAPPDATA").unwrap_or_else(|| roaming.clone());
        let data = local.join("rustdeck");
        Paths {
            config: roaming.join("rustdeck"),
            runtime: data.join("run"),
            data,
        }
    }

    #[cfg(target_os = "macos")]
    fn platform_default() -> Paths {
        let base = home().join("Library/Application Support/rustdeck");
        Paths {
            config: base.join("config"),
            data: base.join("data"),
            runtime: base.join("run"),
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    fn platform_default() -> Paths {
        let env = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let config = env("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home().join(".config"))
            .join("rustdeck");
        let data = env("XDG_DATA_HOME")
            .unwrap_or_else(|| home().join(".local/share"))
            .join("rustdeck");
        let runtime = env("XDG_RUNTIME_DIR")
            .map(|d| d.join("rustdeck"))
            .unwrap_or_else(|| data.join("run"));
        Paths {
            config,
            data,
            runtime,
        }
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.config.join("profiles")
    }

    /// The look library: one `<name>.toml` per look.
    pub fn looks_dir(&self) -> PathBuf {
        self.config.join("looks")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config.join("settings.toml")
    }

    pub fn tokens_file(&self) -> PathBuf {
        self.config.join("tokens.json")
    }

    pub fn assets_dir(&self) -> PathBuf {
        self.data.join("assets")
    }

    /// The LAN API's self-signed certificate and its key (`tls.crt`,
    /// `tls.key`), made when HTTPS is first turned on.
    pub fn tls_dir(&self) -> PathBuf {
        self.config.join("tls")
    }

    /// The daemon's last live states, kept across restarts.
    pub fn live_state_file(&self) -> PathBuf {
        self.data.join("live-state.json")
    }
}

#[cfg(not(target_os = "windows"))]
fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_root_layout() {
        let p = Paths::under("/x");
        assert_eq!(p.profiles_dir(), PathBuf::from("/x/config/profiles"));
        assert_eq!(p.assets_dir(), PathBuf::from("/x/data/assets"));
        assert_eq!(p.tokens_file(), PathBuf::from("/x/config/tokens.json"));
    }
}
