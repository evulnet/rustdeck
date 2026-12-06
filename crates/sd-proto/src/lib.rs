//! Shared serde types for every rustdeck binary: profiles, tiles, actions, live
//! tile state, the LAN API and the local IPC protocol. Pure data plus
//! validation; no I/O.

pub mod api;
pub mod cmdline;
pub mod color;
pub mod focus;
pub mod ids;
pub mod ipc;
pub mod look;
pub mod profile;
pub mod rules;
pub mod source;
pub mod state;

pub use color::Color;
pub use ids::{AssetId, IdError, ProfileName, TileId};
pub use look::{Look, TileLook};
pub use profile::{
    Action, Content, Crop, Fit, HttpMethod, Label, LabelPosition, PressFeedback, Profile, Tile,
    Toggle, SCHEMA_VERSION,
};
pub use rules::{Rule, StateValue};
#[cfg(feature = "schema")]
pub use schemars;
pub use source::{Source, SourceKind};
pub use state::{Line, TileState};

/// Default LAN API port (PLAN.md §4).
pub const DEFAULT_LAN_PORT: u16 = 20520;

/// A validation failure, with a human-readable reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub String);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

pub(crate) fn invalid<T>(msg: impl Into<String>) -> Result<T, Invalid> {
    Err(Invalid(msg.into()))
}
