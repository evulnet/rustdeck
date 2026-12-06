//! On-disk state, all inspectable files (PLAN.md §3): TOML profiles, settings,
//! content-addressed assets, hashed tokens, plus the local IPC endpoint and a
//! blocking IPC client. Only the daemon writes these; the GUI and CLI go
//! through IPC.

pub mod assets;
pub mod atomic;
pub mod autostart;
pub mod backup;
pub mod ipc;
pub mod looks;
pub mod paths;
pub mod profiles;
pub mod settings;
pub mod tokens;

pub use assets::AssetStore;
pub use paths::Paths;
pub use profiles::ProfileStore;
pub use tokens::TokenStore;

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Parse(String),
    Invalid(String),
    NotFound(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "i/o: {e}"),
            ConfigError::Parse(m) => write!(f, "parse: {m}"),
            ConfigError::Invalid(m) => write!(f, "invalid: {m}"),
            ConfigError::NotFound(m) => write!(f, "not found: {m}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<std::io::Error> for ConfigError {
    fn from(e: std::io::Error) -> Self {
        ConfigError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, ConfigError>;

/// Lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Create a directory (and parents) readable only by the current user on Unix.
pub(crate) fn private_dir(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
