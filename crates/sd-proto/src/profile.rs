//! Profiles: the per-key configuration. Stored as TOML, one file per profile.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{invalid, AssetId, Color, Invalid, ProfileName, TileId};

/// Current profile schema. Bump with a migration in `sd-config`.
pub const SCHEMA_VERSION: u32 = 1;

/// Highest key index any supported model has, plus one.
pub const MAX_KEYS: u8 = 64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default = "schema_v")]
    pub schema: u32,
    pub name: ProfileName,
    /// Device backlight, 0..=100.
    #[serde(default = "default_brightness")]
    pub brightness: u8,
    /// What a key does visually while held, unless its tile overrides it.
    #[serde(default)]
    pub press_feedback: PressFeedback,
    /// After a key's action runs, presses of that key within this many ms
    /// don't run it again (so a script can't be fired in a burst). Keys can
    /// override it. Press feedback still shows.
    #[serde(default = "default_cooldown_ms")]
    pub cooldown_ms: u32,
    /// Holding a key at least this long runs its `long_press` action
    /// (keys without one are unaffected).
    #[serde(default = "default_long_press_ms")]
    pub long_press_ms: u32,
    #[serde(default)]
    pub tiles: Vec<Tile>,
}

pub const DEFAULT_LONG_PRESS_MS: u32 = 500;
pub const LONG_PRESS_RANGE_MS: std::ops::RangeInclusive<u32> = 200..=5000;

fn default_long_press_ms() -> u32 {
    DEFAULT_LONG_PRESS_MS
}

pub const DEFAULT_COOLDOWN_MS: u32 = 250;
/// One hour.
pub const MAX_COOLDOWN_MS: u32 = 3_600_000;

fn default_cooldown_ms() -> u32 {
    DEFAULT_COOLDOWN_MS
}

/// Visual feedback while a key is held down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PressFeedback {
    None,
    #[default]
    Dim,
    Brighten,
    /// The image shrinks, as if pushed in.
    ZoomOut,
    /// The image grows.
    ZoomIn,
}

impl PressFeedback {
    pub const ALL: [PressFeedback; 5] = [
        PressFeedback::None,
        PressFeedback::Dim,
        PressFeedback::Brighten,
        PressFeedback::ZoomOut,
        PressFeedback::ZoomIn,
    ];
}

impl std::fmt::Display for PressFeedback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PressFeedback::None => "none",
            PressFeedback::Dim => "dim",
            PressFeedback::Brighten => "brighten",
            PressFeedback::ZoomOut => "zoom out",
            PressFeedback::ZoomIn => "zoom in",
        })
    }
}

fn schema_v() -> u32 {
    SCHEMA_VERSION
}

fn default_brightness() -> u8 {
    70
}

impl Profile {
    pub fn new(name: ProfileName) -> Self {
        Profile {
            schema: SCHEMA_VERSION,
            name,
            brightness: default_brightness(),
            press_feedback: PressFeedback::default(),
            cooldown_ms: DEFAULT_COOLDOWN_MS,
            long_press_ms: DEFAULT_LONG_PRESS_MS,
            tiles: Vec::new(),
        }
    }

    pub fn tile(&self, key: u8) -> Option<&Tile> {
        self.tiles.iter().find(|t| t.key == key)
    }

    /// Every asset this profile refers to (what a backup must carry).
    /// The library looks its live tiles name.
    pub fn look_names(&self) -> Vec<String> {
        let mut n: Vec<String> = self
            .tiles
            .iter()
            .filter_map(|t| match &t.content {
                Content::Live { look: Some(l), .. } => l.name.clone(),
                _ => None,
            })
            .collect();
        n.sort();
        n.dedup();
        n
    }

    pub fn asset_ids(&self) -> Vec<AssetId> {
        let mut ids: Vec<AssetId> = self
            .tiles
            .iter()
            .flat_map(|t| match &t.content {
                Content::Visual {
                    image: Some(id), ..
                } => vec![id.clone()],
                Content::Live {
                    icon, rules, look, ..
                } => icon
                    .iter()
                    .cloned()
                    .chain(rules.iter().filter_map(|r| r.icon.clone()))
                    .chain(
                        look.iter()
                            .flat_map(|l| l.elements.iter().flatten())
                            .filter_map(|e| match e {
                                crate::look::Element::Icon { icon, .. } => icon.clone(),
                                _ => None,
                            }),
                    )
                    .collect(),
                Content::Visual { .. } => vec![],
            })
            .chain(
                self.tiles
                    .iter()
                    .filter_map(|t| t.toggle.as_ref()?.image.clone()),
            )
            .collect();
        ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        ids.dedup();
        ids
    }

    /// The press feedback key `key` uses: its tile's override, else the profile's.
    pub fn press_feedback_for(&self, key: u8) -> PressFeedback {
        self.tile(key)
            .and_then(|t| t.press_feedback)
            .unwrap_or(self.press_feedback)
    }

    /// How long key `key` waits before its action may run again: its tile's
    /// override, else the profile's.
    pub fn cooldown_for(&self, key: u8) -> std::time::Duration {
        let ms = self
            .tile(key)
            .and_then(|t| t.cooldown_ms)
            .unwrap_or(self.cooldown_ms);
        std::time::Duration::from_millis(u64::from(ms))
    }

    /// Put key `from`'s tile on key `to`, and `to`'s (if any) on `from`.
    pub fn move_key(&mut self, from: u8, to: u8) {
        for t in &mut self.tiles {
            if t.key == from {
                t.key = to;
            } else if t.key == to {
                t.key = from;
            }
        }
        self.tiles.sort_by_key(|t| t.key);
    }

    /// Insert or replace the tile on `tile.key`; keeps tiles sorted by key.
    pub fn set_tile(&mut self, tile: Tile) {
        self.tiles.retain(|t| t.key != tile.key);
        self.tiles.push(tile);
        self.tiles.sort_by_key(|t| t.key);
    }

    pub fn clear_tile(&mut self, key: u8) {
        self.tiles.retain(|t| t.key != key);
    }

    /// The key showing live tile `id`, if any.
    pub fn key_for_live(&self, id: &TileId) -> Option<u8> {
        self.tiles.iter().find_map(|t| match &t.content {
            Content::Live { id: i, .. } if i == id => Some(t.key),
            _ => None,
        })
    }

    pub fn live_ids(&self) -> impl Iterator<Item = (&TileId, u8)> {
        self.tiles.iter().filter_map(|t| match &t.content {
            Content::Live { id, .. } => Some((id, t.key)),
            _ => None,
        })
    }

    /// Structural checks. `key_count` is the attached model's key count.
    pub fn validate(&self, key_count: u8) -> Result<(), Invalid> {
        if self.schema != SCHEMA_VERSION {
            return invalid(format!(
                "schema {} (expected {SCHEMA_VERSION})",
                self.schema
            ));
        }
        if self.brightness > 100 {
            return invalid("brightness must be 0..=100");
        }
        let too_long = |ms: u32| ms > MAX_COOLDOWN_MS;
        if !LONG_PRESS_RANGE_MS.contains(&self.long_press_ms) {
            return invalid(format!(
                "long_press_ms must be {}..={}",
                LONG_PRESS_RANGE_MS.start(),
                LONG_PRESS_RANGE_MS.end()
            ));
        }
        if too_long(self.cooldown_ms)
            || self
                .tiles
                .iter()
                .any(|t| t.cooldown_ms.is_some_and(too_long))
        {
            return invalid(format!(
                "cooldown_ms must be at most {MAX_COOLDOWN_MS} (one hour)"
            ));
        }
        let mut keys = HashSet::new();
        let mut live = HashSet::new();
        for t in &self.tiles {
            if t.key >= key_count.min(MAX_KEYS) {
                return invalid(format!(
                    "key {} out of range (device has {key_count})",
                    t.key
                ));
            }
            if !keys.insert(t.key) {
                return invalid(format!("key {} configured twice", t.key));
            }
            if let Content::Live { id, .. } = &t.content {
                if !live.insert(id.clone()) {
                    return invalid(format!("live tile id {id} used on two keys"));
                }
            }
            t.validate()
                .map_err(|e| Invalid(format!("key {}: {e}", t.key)))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tile {
    pub key: u8,
    #[serde(flatten)]
    pub content: Content,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Label>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
    /// Overrides the profile's `press_feedback` for this key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press_feedback: Option<PressFeedback>,
    /// Overrides the profile's `cooldown_ms` for this key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_ms: Option<u32>,
    /// Runs instead of `action` when the key is held for the profile's
    /// `long_press_ms`. With one set, `action` runs on release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_press: Option<Action>,
    /// Makes this a toggle key: each press runs the current state's action
    /// and flips to the other state. Visual keys only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle: Option<Box<Toggle>>,
}

/// A toggle key's second state. Unset fields are the first state's.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Toggle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<Color>,
    /// The image's colour in this state (see the visual tile's `tint`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Label>,
    /// What a press does while the key is in this state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
}

impl Tile {
    pub fn visual(key: u8) -> Tile {
        Tile {
            key,
            content: Content::default_visual(),
            label: None,
            action: None,
            press_feedback: None,
            cooldown_ms: None,
            long_press: None,
            toggle: None,
        }
    }

    fn validate(&self) -> Result<(), Invalid> {
        match &self.content {
            Content::Visual { crop: Some(c), .. } => c.validate()?,
            Content::Live {
                rules,
                stale_after_secs,
                ..
            } => {
                crate::rules::validate_rules(rules)?;
                if let Some(s) = stale_after_secs {
                    if *s == 0 || *s > MAX_STALE_AFTER_SECS {
                        return invalid(format!(
                            "key {}: stale_after_secs must be 1..={MAX_STALE_AFTER_SECS} (a week)",
                            self.key
                        ));
                    }
                }
            }
            Content::Visual { .. } => {}
        }
        if let Some(l) = &self.label {
            l.validate()?;
        }
        if let Some(a) = &self.action {
            a.validate()?;
        }
        if let Some(a) = &self.long_press {
            a.validate()?;
        }
        if let Some(t) = &self.toggle {
            if !matches!(self.content, Content::Visual { .. }) {
                return invalid(format!("key {}: only image keys can toggle", self.key));
            }
            if let Some(l) = &t.label {
                l.validate()?;
            }
            if let Some(a) = &t.action {
                a.validate()?;
            }
        }
        Ok(())
    }

    /// The tile as its toggle's second state shows it: the second state's
    /// image, background and label over the first's. Same key and actions.
    pub fn toggled(&self) -> Tile {
        let mut t = self.clone();
        if let (
            Some(tg),
            Content::Visual {
                image,
                bg,
                crop,
                tint,
                ..
            },
        ) = (&self.toggle, &mut t.content)
        {
            if tg.image.is_some() {
                *image = tg.image.clone();
                *crop = None;
            }
            if let Some(c) = tg.bg {
                *bg = c;
            }
            if tg.tint.is_some() {
                *tint = tg.tint;
            }
            if tg.label.is_some() {
                t.label = tg.label.clone();
            }
        }
        t
    }
}

/// What a key shows. Tagged by `kind` in TOML (`kind = "visual"` / `"live"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Content {
    /// A still or animated (GIF) image from the asset store, fitted to the key.
    Visual {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<AssetId>,
        #[serde(default)]
        fit: Fit,
        #[serde(default = "black")]
        bg: Color,
        /// Region of the source image to use, before fitting.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<Crop>,
        /// Recolour the image: a transparent one (an icon) has its shape
        /// filled with this; an opaque picture is washed with it. Unset: as
        /// it is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<Color>,
    },
    /// Rendered from state pushed over the network (or simulated from the GUI).
    Live {
        id: TileId,
        /// The resting icon: shown before anything is pushed and whenever the
        /// matching rule has no icon of its own (a rule's tint recolours it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<AssetId>,
        /// The icons' colour (the resting icon's, and a rule icon's when
        /// the rule has no tint of its own); a pushed picture is left alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<Color>,
        /// The resting background; pushed state and rules override it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bg: Option<Color>,
        /// Grey the tile out when nothing has been pushed for this long, so a
        /// pusher that died doesn't leave an old status looking current.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stale_after_secs: Option<u32>,
        /// How pushed values look; the first matching rule applies.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rules: Vec<crate::Rule>,
        /// How the values are laid out. None: the classic layout (title,
        /// lines, bar), or the default look of the source feeding it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<crate::look::TileLook>,
    },
}

/// A week.
pub const MAX_STALE_AFTER_SECS: u32 = 7 * 86_400;

fn black() -> Color {
    Color::BLACK
}

impl Content {
    pub fn default_visual() -> Content {
        Content::Visual {
            image: None,
            fit: Fit::Cover,
            bg: Color::BLACK,
            crop: None,
            tint: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// Scale to fill, center-crop the overflow.
    #[default]
    Cover,
    /// Scale to fit inside, letterbox on `bg`.
    Contain,
    /// Scale each axis independently.
    Stretch,
}

impl Fit {
    pub const ALL: [Fit; 3] = [Fit::Cover, Fit::Contain, Fit::Stretch];
}

impl std::fmt::Display for Fit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Fit::Cover => "cover",
            Fit::Contain => "contain",
            Fit::Stretch => "stretch",
        })
    }
}

/// Normalized source rectangle: all values in 0..=1, `x + w <= 1`, `y + h <= 1`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Crop {
    pub const FULL: Crop = Crop {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
    const EPS: f32 = 1e-4;

    pub fn validate(&self) -> Result<(), Invalid> {
        let all = [self.x, self.y, self.w, self.h];
        if all.iter().any(|v| !v.is_finite() || *v < 0.0 || *v > 1.0) {
            return invalid("crop values must be within 0..=1");
        }
        if self.w < 0.01 || self.h < 0.01 {
            return invalid("crop is too small");
        }
        if self.x + self.w > 1.0 + Self::EPS || self.y + self.h > 1.0 + Self::EPS {
            return invalid("crop extends past the image");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Label {
    pub text: String,
    /// Pixel size of the text, 6..=48.
    #[serde(default = "label_size")]
    pub size: f32,
    #[serde(default = "white")]
    pub color: Color,
    #[serde(default)]
    pub position: LabelPosition,
}

fn label_size() -> f32 {
    14.0
}

fn white() -> Color {
    Color::WHITE
}

impl Label {
    pub fn new(text: impl Into<String>) -> Label {
        Label {
            text: text.into(),
            size: label_size(),
            color: Color::WHITE,
            position: LabelPosition::Bottom,
        }
    }

    fn validate(&self) -> Result<(), Invalid> {
        if self.text.chars().count() > 64 {
            return invalid("label longer than 64 characters");
        }
        if !(6.0..=48.0).contains(&self.size) {
            return invalid("label size must be 6..=48");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LabelPosition {
    Top,
    Middle,
    #[default]
    Bottom,
}

impl LabelPosition {
    pub const ALL: [LabelPosition; 3] = [
        LabelPosition::Top,
        LabelPosition::Middle,
        LabelPosition::Bottom,
    ];
}

impl std::fmt::Display for LabelPosition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            LabelPosition::Top => "top",
            LabelPosition::Middle => "middle",
            LabelPosition::Bottom => "bottom",
        })
    }
}

/// What a *physical* key press does. Never reachable from the network.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Action {
    /// Run a local program. `argv[0]` is the program; no shell unless `shell = true`
    /// (then `argv` is joined with spaces and passed to `sh -c` / `cmd /C`).
    Command {
        argv: Vec<String>,
        #[serde(default)]
        shell: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        env: BTreeMap<String, String>,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    /// Make an HTTP request. `body` and header values may use `{{tile.*}}`.
    Http {
        #[serde(default)]
        method: HttpMethod,
        url: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default = "default_timeout")]
        timeout_secs: u64,
    },
    /// Show another profile on this deck (a "page"), remembering this one
    /// for [`Action::Back`]. Keeps the deck's current brightness.
    Page { profile: ProfileName },
    /// Go back to the page this deck came from.
    Back,
    /// Change this deck's brightness by `step` percent (saved to the profile).
    Brightness { step: i8 },
    /// Open a URL or file with the OS's default handler (passed as one
    /// argument; no shell).
    Open { target: String },
    /// Several actions in order. Stops at the first that fails. Steps can't be
    /// sequences themselves.
    Sequence { steps: Vec<Action> },
    /// Pause a sequence (only valid as one of its steps).
    Wait { ms: u32 },
}

/// The most steps a sequence may have.
pub const MAX_SEQUENCE_STEPS: usize = 16;
/// The longest single wait, and all of a sequence's waits together.
pub const MAX_WAIT_MS: u32 = 60_000;
pub const MAX_SEQUENCE_WAIT_MS: u64 = 300_000;

/// The longest `Open` target.
pub const MAX_OPEN_TARGET: usize = 2048;

/// Whether an `Open` target is a URL (`https://…`, `mailto:…`) rather than a
/// file path. A drive letter (`C:\…`) isn't a scheme.
pub fn open_target_is_url(t: &str) -> bool {
    let Some((scheme, rest)) = t.trim().split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && !rest.is_empty()
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn default_timeout() -> u64 {
    10
}

impl Action {
    pub fn timeout_secs(&self) -> u64 {
        match self {
            Action::Command { timeout_secs, .. } | Action::Http { timeout_secs, .. } => {
                *timeout_secs
            }
            _ => default_timeout(),
        }
    }

    /// Handled by the daemon itself (pages, brightness), not run as a process
    /// or request.
    pub fn is_builtin(&self) -> bool {
        matches!(
            self,
            Action::Page { .. } | Action::Back | Action::Brightness { .. }
        )
    }

    /// Check an action a key runs (anything but a bare `wait`).
    pub fn validate(&self) -> Result<(), Invalid> {
        if let Action::Wait { .. } = self {
            return invalid("wait only makes sense as a step of a sequence");
        }
        self.validate_step()
    }

    fn validate_step(&self) -> Result<(), Invalid> {
        if !(1..=300).contains(&self.timeout_secs()) {
            return invalid("timeout must be 1..=300 seconds");
        }
        match self {
            Action::Command { argv, .. } => {
                if argv.is_empty() || argv[0].trim().is_empty() {
                    return invalid("command needs a program in argv[0]");
                }
            }
            Action::Brightness { step } => {
                if *step == 0 || !(-100..=100).contains(step) {
                    return invalid("brightness step must be -100..=100 and not 0");
                }
            }
            Action::Open { target } => {
                let t = target.trim();
                if t.is_empty() || t.len() > MAX_OPEN_TARGET {
                    return invalid(format!(
                        "open: target must be 1..={MAX_OPEN_TARGET} characters"
                    ));
                }
                if t.starts_with('-') || t.chars().any(char::is_control) {
                    return invalid(
                        "open: target can't start with '-' or contain control characters",
                    );
                }
            }
            Action::Page { .. } | Action::Back => {}
            Action::Wait { ms } => {
                if !(1..=MAX_WAIT_MS).contains(ms) {
                    return invalid(format!("wait must be 1..={MAX_WAIT_MS} ms"));
                }
            }
            Action::Sequence { steps } => {
                if steps.is_empty() || steps.len() > MAX_SEQUENCE_STEPS {
                    return invalid(format!("a sequence needs 1..={MAX_SEQUENCE_STEPS} steps"));
                }
                let mut waited = 0u64;
                for (n, s) in steps.iter().enumerate() {
                    if let Action::Sequence { .. } = s {
                        return invalid("a sequence can't contain a sequence");
                    }
                    if let Action::Wait { ms } = s {
                        waited += u64::from(*ms);
                    }
                    s.validate_step()
                        .map_err(|e| Invalid(format!("step {}: {}", n + 1, e.0)))?;
                }
                if waited > MAX_SEQUENCE_WAIT_MS {
                    return invalid("a sequence's waits add up to more than 5 minutes");
                }
            }
            Action::Http { url, headers, .. } => {
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return invalid("http url must start with http:// or https://");
                }
                for k in headers.keys() {
                    if k.is_empty()
                        || !k
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                    {
                        return invalid(format!("bad header name {k:?}"));
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Delete,
}

impl HttpMethod {
    pub const ALL: [HttpMethod; 4] = [
        HttpMethod::Get,
        HttpMethod::Post,
        HttpMethod::Put,
        HttpMethod::Delete,
    ];
}

impl std::fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Delete => "DELETE",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_targets_tell_urls_from_paths() {
        for url in [
            "https://example.com",
            "mailto:a@example.com",
            "steam://run/1",
        ] {
            assert!(open_target_is_url(url), "{url}");
        }
        for path in [
            r"C:\Docs\notes.txt",
            "/srv/media/notes.txt",
            "notes.txt",
            "C:",
            "x:",
        ] {
            assert!(!open_target_is_url(path), "{path}");
        }
    }

    #[test]
    fn sequences_validate_and_parse() {
        let a: Tile = toml::from_str(
            r#"
key = 0
kind = "visual"
action = { type = "sequence", steps = [
  { type = "page", profile = "media" },
  { type = "wait", ms = 500 },
  { type = "brightness", step = 10 },
] }
"#,
        )
        .unwrap();
        let Some(Action::Sequence { steps }) = &a.action else {
            panic!("{:?}", a.action)
        };
        assert_eq!(steps.len(), 3);
        assert!(a.action.as_ref().unwrap().validate().is_ok());
        let seq = |steps: Vec<Action>| Action::Sequence { steps }.validate().is_ok();
        assert!(!seq(vec![]), "empty");
        assert!(!seq(vec![Action::Back; MAX_SEQUENCE_STEPS + 1]), "too long");
        assert!(
            !seq(vec![Action::Sequence {
                steps: vec![Action::Back]
            }]),
            "nested"
        );
        assert!(!seq(vec![Action::Wait { ms: 0 }]));
        assert!(
            !seq(vec![Action::Wait { ms: MAX_WAIT_MS }; 6]),
            "waits over 5 min"
        );
        assert!(!seq(vec![Action::Brightness { step: 0 }]), "a bad step");
        assert!(Action::Wait { ms: 10 }.validate().is_err(), "wait alone");
    }

    #[test]
    fn built_in_actions_validate_and_parse() {
        let ok = |a: Action| a.validate().is_ok();
        assert!(ok(Action::Back));
        assert!(ok(Action::Brightness { step: -10 }));
        assert!(!ok(Action::Brightness { step: 0 }));
        assert!(!ok(Action::Brightness {
            step: 101_i16 as i8
        }));
        assert!(ok(Action::Open {
            target: "https://example.com".into()
        }));
        assert!(!ok(Action::Open { target: " ".into() }));
        assert!(!ok(Action::Open {
            target: "--version".into()
        }));
        assert!(!ok(Action::Open {
            target: "a\nb".into()
        }));
        let t: Tile = toml::from_str(
            "key = 1\nkind = \"visual\"\naction = { type = \"page\", profile = \"media\" }",
        )
        .unwrap();
        assert!(matches!(t.action, Some(Action::Page { .. })));
        let t: Tile =
            toml::from_str("key = 1\nkind = \"visual\"\naction = { type = \"back\" }").unwrap();
        assert_eq!(t.action, Some(Action::Back));
        assert!(Action::Back.is_builtin() && !Action::Open { target: "x".into() }.is_builtin());
    }

    const EXAMPLE: &str = r##"
name = "default"
brightness = 60

[[tiles]]
key = 0
kind = "visual"
image = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png"
fit = "contain"
bg = "#102030"
crop = { x = 0.1, y = 0.0, w = 0.5, h = 0.5 }
label = { text = "Lights", position = "top" }
action = { type = "http", method = "POST", url = "http://ha.lan/api", body = "{\"on\":true}" }

[[tiles]]
key = 4
kind = "live"
id = "nas.disk"
action = { type = "command", argv = ["notify-send", "hi"] }
"##;

    #[test]
    fn parses_example_toml_with_defaults() {
        let p: Profile = toml::from_str(EXAMPLE).unwrap();
        assert_eq!(p.schema, SCHEMA_VERSION);
        assert_eq!(p.brightness, 60);
        let t0 = p.tile(0).unwrap();
        match &t0.content {
            Content::Visual { fit, bg, crop, .. } => {
                assert_eq!(*fit, Fit::Contain);
                assert_eq!(*bg, Color([0x10, 0x20, 0x30]));
                assert_eq!(crop.unwrap().w, 0.5);
            }
            other => panic!("{other:?}"),
        }
        let l = t0.label.as_ref().unwrap();
        assert_eq!(
            (l.size, l.color, l.position),
            (14.0, Color::WHITE, LabelPosition::Top)
        );
        assert!(matches!(
            t0.action,
            Some(Action::Http {
                method: HttpMethod::Post,
                timeout_secs: 10,
                ..
            })
        ));
        assert_eq!(p.key_for_live(&TileId::new("nas.disk").unwrap()), Some(4));
        p.validate(15).unwrap();
    }

    #[test]
    fn toml_round_trip() {
        let p: Profile = toml::from_str(EXAMPLE).unwrap();
        let s = toml::to_string(&p).unwrap();
        let q: Profile = toml::from_str(&s).unwrap();
        assert_eq!(p, q);
    }

    #[test]
    fn json_round_trip() {
        let p: Profile = toml::from_str(EXAMPLE).unwrap();
        let q: Profile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(p, q);
    }

    #[test]
    fn validation_rejects_bad_profiles() {
        let base: Profile = toml::from_str(EXAMPLE).unwrap();
        let mut p = base.clone();
        p.tiles.push(Tile::visual(0));
        assert!(p.validate(15).unwrap_err().0.contains("twice"));

        let mut p = base.clone();
        p.tiles.push(Tile::visual(15));
        assert!(p.validate(15).unwrap_err().0.contains("out of range"));

        let mut p = base.clone();
        p.tiles.push(Tile {
            key: 5,
            content: Content::Live {
                look: None,
                id: TileId::new("nas.disk").unwrap(),
                icon: None,
                bg: None,
                stale_after_secs: None,
                rules: vec![],
                tint: None,
            },
            label: None,
            action: None,
            press_feedback: None,
            cooldown_ms: None,
            long_press: None,
            toggle: None,
        });
        assert!(p.validate(15).unwrap_err().0.contains("two keys"));

        let mut p = base.clone();
        p.brightness = 101;
        assert!(p.validate(15).is_err());

        let mut t = Tile::visual(6);
        t.action = Some(Action::Command {
            argv: vec![],
            shell: false,
            cwd: None,
            env: BTreeMap::new(),
            timeout_secs: 5,
        });
        let mut p = base.clone();
        p.set_tile(t);
        assert!(p.validate(15).unwrap_err().0.contains("argv"));

        let mut t = Tile::visual(6);
        t.action = Some(Action::Http {
            method: HttpMethod::Get,
            url: "file:///etc/passwd".into(),
            headers: BTreeMap::new(),
            body: None,
            timeout_secs: 5,
        });
        let mut p = base.clone();
        p.set_tile(t);
        assert!(p.validate(15).unwrap_err().0.contains("http"));

        let mut t = Tile::visual(6);
        t.content = Content::Visual {
            image: None,
            fit: Fit::Cover,
            bg: Color::BLACK,
            crop: Some(Crop {
                x: 0.6,
                y: 0.0,
                w: 0.6,
                h: 0.5,
            }),
            tint: None,
        };
        let mut p = base;
        p.set_tile(t);
        assert!(p.validate(15).unwrap_err().0.contains("crop"));
    }

    #[test]
    fn unknown_action_type_is_rejected() {
        let src = "name = \"x\"\n[[tiles]]\nkey = 0\nkind = \"visual\"\naction = { type = \"shell\", cmd = \"rm -rf /\" }\n";
        assert!(toml::from_str::<Profile>(src).is_err());
    }

    #[test]
    fn set_tile_replaces_and_sorts() {
        let mut p = Profile::new(ProfileName::default());
        p.set_tile(Tile::visual(3));
        p.set_tile(Tile::visual(1));
        p.set_tile(Tile {
            label: Some(Label::new("x")),
            ..Tile::visual(3)
        });
        assert_eq!(
            p.tiles.iter().map(|t| t.key).collect::<Vec<_>>(),
            vec![1, 3]
        );
        assert!(p.tile(3).unwrap().label.is_some());
        p.clear_tile(1);
        assert_eq!(p.tiles.len(), 1);
        // Moving onto an empty key moves; onto a used one swaps.
        p.set_tile(Tile::visual(5));
        p.move_key(3, 0);
        assert_eq!(
            p.tiles.iter().map(|t| t.key).collect::<Vec<_>>(),
            vec![0, 5]
        );
        assert!(p.tile(0).unwrap().label.is_some());
        p.move_key(5, 0);
        assert_eq!(
            p.tiles.iter().map(|t| t.key).collect::<Vec<_>>(),
            vec![0, 5]
        );
        assert!(p.tile(5).unwrap().label.is_some());
        assert!(p.tile(0).unwrap().label.is_none());
    }
}
