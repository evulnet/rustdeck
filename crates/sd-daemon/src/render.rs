//! Turns profile + live state into per-key device frames via `sd-render`, with
//! a content-hash cache so unchanged keys are neither re-rendered nor re-sent.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use base64::Engine;
use sd_config::AssetStore;
use sd_hw::Kind;
use sd_proto::{Content, PressFeedback, Profile, Tile, TileId, TileState};
use sd_render::decode::{decode_with, Decoded};
use sd_render::gif::MAX_FRAMES;
use sd_render::{
    encode_for_device, encode_png, press_tile, render_live_tile, render_visual, RenderedTile,
};

use crate::device::KeyFrames;

pub struct RenderedKey {
    pub hash: u64,
    pub frames: KeyFrames,
    /// What to show while the key is held (`None`: no press feedback).
    pub pressed: Option<KeyFrames>,
    pub preview_png_b64: String,
}

#[derive(Default)]
pub struct RenderCache {
    by_hash: HashMap<u64, Arc<RenderedKey>>,
}

fn key_hash(
    kind: Kind,
    tile: Option<&Tile>,
    state: Option<&TileState>,
    stale: bool,
    feedback: PressFeedback,
) -> u64 {
    let mut h = DefaultHasher::new();
    stale.hash(&mut h);
    format!("{kind:?}").hash(&mut h);
    feedback.hash(&mut h);
    serde_json::to_string(&tile)
        .unwrap_or_default()
        .hash(&mut h);
    serde_json::to_string(&state)
        .unwrap_or_default()
        .hash(&mut h);
    h.finish()
}

fn decode_capped(bytes: &[u8]) -> Option<Decoded> {
    decode_with(bytes, MAX_FRAMES, |f| f).ok()
}

impl RenderCache {
    /// Render every key of `kind`. Cheap for keys whose inputs are unchanged.
    pub fn render_all(
        &mut self,
        kind: Kind,
        profile: &Profile,
        live: &HashMap<TileId, TileState>,
        stale: &HashSet<TileId>,
        toggled: &HashSet<u8>,
        assets: &AssetStore,
    ) -> Vec<Arc<RenderedKey>> {
        let mut next = HashMap::new();
        let out = (0..kind.key_count())
            .map(|key| {
                let flipped = shown(profile, toggled, key);
                let tile = flipped.as_ref().or(profile.tile(key));
                let (state, is_stale) = match tile.map(|t| &t.content) {
                    Some(Content::Live { id, .. }) => (live.get(id), stale.contains(id)),
                    _ => (None, false),
                };
                let feedback = profile.press_feedback_for(key);
                let hash = key_hash(kind, tile, state, is_stale, feedback);
                let r = match self.by_hash.get(&hash) {
                    Some(r) => r.clone(),
                    None => Arc::new(render_key(
                        kind, tile, state, is_stale, feedback, assets, hash,
                    )),
                };
                next.insert(hash, r.clone());
                r
            })
            .collect();
        self.by_hash = next;
        out
    }
}

/// Key `key`'s tile in its second state, if it is a toggle that is on.
fn shown(profile: &Profile, toggled: &HashSet<u8>, key: u8) -> Option<Tile> {
    if !toggled.contains(&key) {
        return None;
    }
    profile
        .tile(key)
        .filter(|t| t.toggle.is_some())
        .map(Tile::toggled)
}

/// Every frame of key `key` as PNGs, for the GUI's animated preview. Rendered
/// on demand (not kept), since only an open GUI ever asks.
pub fn preview_frames(
    kind: Kind,
    profile: &Profile,
    live: &HashMap<TileId, TileState>,
    stale: &HashSet<TileId>,
    toggled: &HashSet<u8>,
    assets: &AssetStore,
    key: u8,
) -> Vec<(Vec<u8>, std::time::Duration)> {
    let flipped = shown(profile, toggled, key);
    let tile = flipped.as_ref().or(profile.tile(key));
    let (state, is_stale) = match tile.map(|t| &t.content) {
        Some(Content::Live { id, .. }) => (live.get(id), stale.contains(id)),
        _ => (None, false),
    };
    render_tile(kind, tile, state, is_stale, assets)
        .frames
        .iter()
        .map(|(img, d)| (encode_png(img), *d))
        .collect()
}

fn render_key(
    kind: Kind,
    tile: Option<&Tile>,
    state: Option<&TileState>,
    stale: bool,
    feedback: PressFeedback,
    assets: &AssetStore,
    hash: u64,
) -> RenderedKey {
    let rendered = render_tile(kind, tile, state, stale, assets);
    let preview = base64::engine::general_purpose::STANDARD.encode(encode_png(rendered.first()));
    let encode = |t: &RenderedTile| -> KeyFrames {
        Arc::new(
            t.frames
                .iter()
                .map(|(img, d)| (encode_for_device(kind, img), *d))
                .collect(),
        )
    };
    RenderedKey {
        hash,
        frames: encode(&rendered),
        pressed: press_tile(&rendered, feedback).map(|p| encode(&p)),
        preview_png_b64: preview,
    }
}

fn render_tile(
    kind: Kind,
    tile: Option<&Tile>,
    state: Option<&TileState>,
    stale: bool,
    assets: &AssetStore,
) -> RenderedTile {
    let px = kind.key_px();
    match tile {
        None => render_visual(px, &Content::default_visual(), None, None),
        Some(t) => match &t.content {
            Content::Visual { image, .. } => {
                let decoded = image.as_ref().and_then(|id| match assets.get(id) {
                    Ok(b) => decode_capped(&b).or_else(|| {
                        eprintln!("key {}: could not decode asset {id}", t.key);
                        None
                    }),
                    Err(e) => {
                        eprintln!("key {}: {e}", t.key);
                        None
                    }
                });
                render_visual(px, &t.content, t.label.as_ref(), decoded.as_ref())
            }
            Content::Live {
                id,
                icon,
                bg,
                rules,
                ..
            } => {
                let decoded = state
                    .and_then(|s| s.image.as_ref())
                    .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
                    .and_then(|b| decode_capped(&b));
                let value = state.and_then(|s| s.rule_value());
                let rule = sd_proto::rules::first_match(rules, value.as_ref());
                let load = |id: &sd_proto::AssetId, what: &str| match assets.get(id) {
                    Ok(b) => decode_capped(&b),
                    Err(e) => {
                        eprintln!("key {}: {what}: {e}", t.key);
                        None
                    }
                };
                let rule_icon = rule
                    .and_then(|r| r.icon.as_ref())
                    .and_then(|id| load(id, "rule icon"));
                let resting = icon.as_ref().and_then(|id| load(id, "icon"));
                render_live_tile(
                    px,
                    id.as_str(),
                    sd_render::LiveLook {
                        icon: resting.as_ref(),
                        bg: *bg,
                        label: t.label.as_ref(),
                        stale,
                    },
                    state,
                    decoded.as_ref(),
                    rule,
                    rule_icon.as_ref(),
                )
            }
        },
    }
}
