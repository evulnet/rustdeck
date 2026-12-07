//! Turns profile + live state into per-key device frames via `sd-render`, with
//! a content-hash cache so unchanged keys are neither re-rendered nor re-sent.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use base64::Engine;
use sd_config::AssetStore;
use sd_hw::Kind;
use sd_proto::state::History;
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

/// Which look each live tile gets, besides its own choice.
#[derive(Clone, Default)]
pub struct LookLib {
    pub looks: Arc<std::collections::BTreeMap<String, sd_proto::Look>>,
    /// The default look of each tile a built-in source feeds.
    pub defaults: HashMap<TileId, &'static str>,
}

impl LookLib {
    /// The look `tile` is drawn with: its own choice (on top of the named
    /// library look), else its source's default; `None` = the classic layout.
    pub fn resolve(&self, tile: &Tile) -> Option<sd_proto::Look> {
        let Content::Live { id, look, .. } = &tile.content else {
            return None;
        };
        sd_proto::look::resolve_look(look.as_ref(), self.defaults.get(id).copied(), &self.looks)
    }
}

/// What rendering reads besides the profile and live states.
#[derive(Clone)]
pub struct RenderCtx {
    pub assets: Arc<AssetStore>,
    pub lib: LookLib,
    /// Each live tile's recent readings, for graphs.
    pub history: HashMap<TileId, Arc<History>>,
}

impl RenderCtx {
    /// `tile`'s history, if it's a live tile whose look draws a graph.
    fn history_for(&self, tile: Option<&Tile>, look: Option<&sd_proto::Look>) -> Option<&History> {
        if !look.is_some_and(sd_proto::Look::has_graph) {
            return None;
        }
        match &tile?.content {
            Content::Live { id, .. } => self.history.get(id).map(|h| &**h),
            _ => None,
        }
    }
}

/// One key's inputs, besides the device kind and assets.
#[derive(Clone, Copy)]
struct KeyInput<'a> {
    tile: Option<&'a Tile>,
    state: Option<&'a TileState>,
    stale: bool,
    look: Option<&'a sd_proto::Look>,
    /// Only for a look with a graph, so the rest don't re-render on each push.
    history: Option<&'a History>,
}

#[derive(Default)]
pub struct RenderCache {
    by_hash: HashMap<u64, Arc<RenderedKey>>,
}

fn key_hash(kind: Kind, k: KeyInput<'_>, feedback: PressFeedback) -> u64 {
    let KeyInput {
        tile,
        state,
        stale,
        look,
        history,
    } = k;
    let mut h = DefaultHasher::new();
    serde_json::to_string(&history)
        .unwrap_or_default()
        .hash(&mut h);
    stale.hash(&mut h);
    serde_json::to_string(&look)
        .unwrap_or_default()
        .hash(&mut h);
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
        ctx: &RenderCtx,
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
                let look = tile.and_then(|t| ctx.lib.resolve(t));
                let k = KeyInput {
                    tile,
                    state,
                    stale: is_stale,
                    look: look.as_ref(),
                    history: ctx.history_for(tile, look.as_ref()),
                };
                let hash = key_hash(kind, k, feedback);
                let r = match self.by_hash.get(&hash) {
                    Some(r) => r.clone(),
                    None => Arc::new(RenderedKey {
                        hash,
                        ..render_key(kind, k, feedback, &ctx.assets)
                    }),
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
    ctx: &RenderCtx,
    key: u8,
) -> Vec<(Vec<u8>, std::time::Duration)> {
    let flipped = shown(profile, toggled, key);
    let tile = flipped.as_ref().or(profile.tile(key));
    let (state, is_stale) = match tile.map(|t| &t.content) {
        Some(Content::Live { id, .. }) => (live.get(id), stale.contains(id)),
        _ => (None, false),
    };
    let look = tile.and_then(|t| ctx.lib.resolve(t));
    let k = KeyInput {
        tile,
        state,
        stale: is_stale,
        look: look.as_ref(),
        history: ctx.history_for(tile, look.as_ref()),
    };
    render_tile(kind, k, &ctx.assets)
        .frames
        .iter()
        .map(|(img, d)| (encode_png(img), *d))
        .collect()
}

fn render_key(
    kind: Kind,
    k: KeyInput<'_>,
    feedback: PressFeedback,
    assets: &AssetStore,
) -> RenderedKey {
    let rendered = render_tile(kind, k, assets);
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
        hash: 0, // set by the caller
        frames: encode(&rendered),
        pressed: press_tile(&rendered, feedback).map(|p| encode(&p)),
        preview_png_b64: preview,
    }
}

fn render_tile(kind: Kind, k: KeyInput<'_>, assets: &AssetStore) -> RenderedTile {
    let KeyInput {
        tile,
        state,
        stale,
        look,
        history,
    } = k;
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
                tint,
                ..
            } => {
                let decoded = state
                    .and_then(|s| s.image.as_ref())
                    .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
                    .and_then(|b| decode_capped(&b));
                let rule = sd_proto::rules::first_match_state(rules, state);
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
                let tile_look = sd_render::LiveLook {
                    icon: resting.as_ref(),
                    bg: *bg,
                    tint: *tint,
                    label: t.label.as_ref(),
                    stale,
                };
                match (look, state) {
                    // A look needs values; until the first push the classic
                    // layout shows the tile's id in grey.
                    (Some(look), Some(_)) => {
                        let icons = look
                            .assets()
                            .filter_map(|a| Some((a.clone(), load(a, "look icon")?)))
                            .collect();
                        sd_render::render_look(
                            px,
                            &sd_render::LookInput {
                                look,
                                state,
                                state_image: decoded.as_ref(),
                                rule,
                                rule_icon: rule_icon.as_ref(),
                                icons: &icons,
                                tile: tile_look,
                                history,
                            },
                        )
                    }
                    _ => render_live_tile(
                        px,
                        id.as_str(),
                        tile_look,
                        state,
                        decoded.as_ref(),
                        rule,
                        rule_icon.as_ref(),
                    ),
                }
            }
        },
    }
}
