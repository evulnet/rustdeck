//! Live states saved across restarts (`<data>/live-state.json`).
//!
//! A restored state is shown greyed out ("stale") until its pusher sends a
//! fresh one: the daemon can't know whether it is still true.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sd_proto::{TileId, TileState};
use serde::{Deserialize, Serialize};

use crate::core::Seen;

/// Images bigger than this aren't saved (the state is, without its image).
const MAX_SAVED_IMAGE_B64: usize = 256 * 1024;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    live: BTreeMap<String, SavedLive>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SavedLive {
    state: TileState,
    at_unix: u64,
    source: String,
}

pub fn load(path: &Path, max: usize) -> HashMap<TileId, (TileState, Seen)> {
    let saved: Saved = match std::fs::read(path) {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(s) => s,
            Err(e) => {
                eprintln!(
                    "{}: {e}; starting without saved live states",
                    path.display()
                );
                return HashMap::new();
            }
        },
        Err(_) => return HashMap::new(),
    };
    saved
        .live
        .into_iter()
        .filter_map(|(id, s)| {
            let id = TileId::new(id).ok()?;
            s.state.validate().ok()?;
            let seen = Seen {
                at: UNIX_EPOCH + Duration::from_secs(s.at_unix),
                source: s.source,
                restored: true,
            };
            Some((id, (s.state, seen)))
        })
        .take(max)
        .collect()
}

pub fn save(
    path: &Path,
    live: &HashMap<TileId, TileState>,
    seen: &HashMap<TileId, Seen>,
) -> std::io::Result<()> {
    let saved = Saved {
        live: live
            .iter()
            .map(|(id, state)| {
                let mut state = state.clone();
                if state
                    .image
                    .as_ref()
                    .is_some_and(|i| i.len() > MAX_SAVED_IMAGE_B64)
                {
                    state.image = None;
                }
                let (at, source) = match seen.get(id) {
                    Some(s) => (s.at, s.source.clone()),
                    None => (SystemTime::now(), "?".into()),
                };
                let at_unix = at
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                (
                    id.as_str().to_string(),
                    SavedLive {
                        state,
                        at_unix,
                        source,
                    },
                )
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&saved).map_err(std::io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    sd_config::atomic::write_atomic(path, &bytes)
}
