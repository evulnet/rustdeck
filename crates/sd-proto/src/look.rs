//! Looks: how a live tile draws its values. A look is a background, named
//! colours, and a list of elements (text from a template, a bar, an icon)
//! placed in percent of the key, so one look fits every model. Looks come
//! from a library (built in, or `<config>/looks/<name>.toml`); a tile names
//! one and may override its colours, background or elements. Rules then set
//! named colours by value (e.g. `accent` yellow at 75 %, red at 95 %).
//!
//! ```toml
//! # <config>/looks/meter.toml
//! colors = { accent = "#30c060" }
//! [[elements]]
//! type = "text"
//! text = "{title}"
//! y = 4
//! size = 14
//! [[elements]]
//! type = "text"
//! text = "{percent:.0}%"
//! y = 30
//! size = 26
//! color = "accent"
//! [[elements]]
//! type = "bar"
//! value = "percent"
//! y = 82
//! color = "accent"
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{invalid, AssetId, Color, Invalid, StateValue};

pub const MAX_ELEMENTS: usize = 12;
pub const MAX_COLORS: usize = 16;
pub const MAX_TEMPLATE_CHARS: usize = 128;
/// Biggest text size (px on a 72 px key; scaled for other models).
pub const MAX_TEXT_SIZE: f32 = 64.0;
pub const MIN_TEXT_SIZE: f32 = 6.0;

/// A look: drawn bottom to top, background first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Look {
    /// Named colours the elements and `bg` refer to; rules can change them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "schema",
        schemars(extend(
            "maxProperties" = 16,
            "propertyNames" = { "pattern": "^[a-z0-9_]{1,32}$" }
        ))
    )]
    pub colors: BTreeMap<String, Color>,
    /// `#rrggbb` or a colour name. Default: the tile's resting background.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    /// Drawn in order, background first. At most 12.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(length(max = 12)))]
    pub elements: Vec<Element>,
    /// Thresholds: named colours that change with a value (`accent` yellow
    /// from 75 %, red from 90 %). Every stop that matches applies, in order,
    /// so a later one wins. At most 8.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(length(max = 8)))]
    pub stops: Vec<Stop>,
}

/// At most this many stops in a look.
pub const MAX_STOPS: usize = 8;

/// One threshold: while `field` is at least `min` and below `max` (either
/// may be left out), the look's named `colors` are replaced by these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Stop {
    /// The value it tests, e.g. `percent`.
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    pub colors: BTreeMap<String, Color>,
}

impl Stop {
    fn matches(&self, v: Option<StateValue>) -> bool {
        let Some(n) = v.and_then(|v| v.as_number()) else {
            return false;
        };
        self.min.is_none_or(|m| n >= m) && self.max.is_none_or(|m| n < m)
    }
}

impl Look {
    /// The named colours with every matching stop applied.
    pub fn colors_for(
        &self,
        value: impl Fn(&str) -> Option<StateValue>,
    ) -> BTreeMap<String, Color> {
        let mut c = self.colors.clone();
        for s in &self.stops {
            if s.matches(value(&s.field)) {
                c.extend(s.colors.iter().map(|(k, v)| (k.clone(), *v)));
            }
        }
        c
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Element {
    /// Text from a template: `{name}` is a value, `{name:.1}` a number with
    /// one decimal. Shrinks (to 60 %) and then elides to fit the width.
    Text {
        #[cfg_attr(feature = "schema", schemars(length(max = 128)))]
        text: String,
        /// Top edge, percent of the key's height.
        #[serde(default)]
        #[cfg_attr(feature = "schema", schemars(range(min = 0, max = 100)))]
        y: f32,
        /// Pixels on a 72 px key.
        #[serde(default = "default_size")]
        #[cfg_attr(feature = "schema", schemars(range(min = 6, max = 64)))]
        size: f32,
        /// `#rrggbb` or a colour name. Default: the text colour (`fg`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default)]
        align: Align,
    },
    /// A horizontal bar filled by `value` between `min` and `max`.
    Bar {
        /// The value's name, e.g. `percent`.
        value: String,
        #[serde(default)]
        min: f64,
        #[serde(default = "hundred")]
        max: f64,
        /// Top edge and height, percent of the key.
        #[serde(default = "bar_y")]
        #[cfg_attr(feature = "schema", schemars(range(min = 0, max = 100)))]
        y: f32,
        #[serde(default = "bar_height")]
        #[cfg_attr(feature = "schema", schemars(range(min = 0, max = 100)))]
        height: f32,
        /// The filled part. Default: the text colour.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        /// The empty part. Default: dark grey.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<String>,
    },
    /// A picture: `icon`, or with none, the tile's own (a rule's icon, the
    /// pushed image, or the resting icon). Square, `size` percent of the key,
    /// centred on `x`, top at `y`.
    Icon {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<AssetId>,
        #[serde(default = "fifty")]
        #[cfg_attr(feature = "schema", schemars(range(min = 0, max = 100)))]
        x: f32,
        #[serde(default)]
        #[cfg_attr(feature = "schema", schemars(range(min = 0, max = 100)))]
        y: f32,
        #[serde(default = "fifty")]
        #[cfg_attr(feature = "schema", schemars(range(min = 0, max = 100)))]
        size: f32,
        /// Recolour it (see rule tint). A colour name works here too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tint: Option<String>,
    },
    /// A small area chart of `value`'s recent readings (the daemon keeps
    /// the last 120 of each, in memory), the newest on the right.
    Graph {
        /// The value's name, e.g. `percent`.
        value: String,
        /// The value at the bottom and at the top. Default: the readings'
        /// own range.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        /// How many readings it spans (2..=120).
        #[serde(default = "thirty")]
        #[cfg_attr(feature = "schema", schemars(range(min = 2, max = 120)))]
        points: u16,
        /// Top edge and height, percent of the key.
        #[serde(default = "graph_y")]
        #[cfg_attr(feature = "schema", schemars(range(min = 0, max = 100)))]
        y: f32,
        #[serde(default = "graph_height")]
        #[cfg_attr(feature = "schema", schemars(range(min = 0, max = 100)))]
        height: f32,
        /// Default: the text colour.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
}

fn thirty() -> u16 {
    30
}
fn graph_y() -> f32 {
    60.0
}
fn graph_height() -> f32 {
    36.0
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

impl Align {
    pub const ALL: [Align; 3] = [Align::Left, Align::Center, Align::Right];
}

impl std::fmt::Display for Align {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Align::Left => "left",
            Align::Center => "centre",
            Align::Right => "right",
        })
    }
}

fn default_size() -> f32 {
    14.0
}
fn hundred() -> f64 {
    100.0
}
fn bar_y() -> f32 {
    84.0
}
fn bar_height() -> f32 {
    11.0
}
fn fifty() -> f32 {
    50.0
}

/// A tile's choice of look: a library look by name, with parts replaced.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TileLook {
    /// A look from the library. None: start from an empty look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Added to (and replacing) the named look's colours.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    /// Replaces the named look's elements.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elements: Option<Vec<Element>>,
    /// Replaces the named look's thresholds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stops: Option<Vec<Stop>>,
}

impl TileLook {
    /// This choice applied to `base` (the named look, if found).
    pub fn resolve(&self, base: Option<&Look>) -> Look {
        let mut l = base.cloned().unwrap_or_default();
        l.colors
            .extend(self.colors.iter().map(|(k, v)| (k.clone(), *v)));
        if self.bg.is_some() {
            l.bg = self.bg.clone();
        }
        if let Some(e) = &self.elements {
            l.elements = e.clone();
        }
        if let Some(s) = &self.stops {
            l.stops = s.clone();
        }
        l
    }

    pub fn validate(&self) -> Result<(), Invalid> {
        if let Some(n) = &self.name {
            check_look_name(n)?;
        }
        Look {
            colors: self.colors.clone(),
            bg: self.bg.clone(),
            elements: self.elements.clone().unwrap_or_default(),
            stops: self.stops.clone().unwrap_or_default(),
        }
        .validate()
    }
}

/// The name a tile uses to ask for the classic layout (title, lines,
/// progress bar) even when its source has a default look. Reserved: no
/// library look may take it.
pub const CLASSIC: &str = "classic";

/// The look a live tile is drawn with: its own choice (on top of the named
/// library look), else its source's default look; `None` = the classic layout.
/// A name that isn't in the library (deleted, renamed, not restored) gets the
/// classic layout too, unless the tile has elements of its own, rather than a
/// blank key.
pub fn resolve_look(
    choice: Option<&TileLook>,
    source_default: Option<&str>,
    lib: &BTreeMap<String, Look>,
) -> Option<Look> {
    match choice {
        Some(tl) if tl.name.as_deref() == Some(CLASSIC) => None,
        Some(tl) => match tl.name.as_ref().map(|n| lib.get(n)) {
            Some(None) if tl.elements.is_none() => None,
            base => Some(tl.resolve(base.flatten())),
        },
        None => source_default.and_then(|n| lib.get(n)).cloned(),
    }
}

/// A name a library look can be saved under: a look name, but not
/// [`CLASSIC`].
pub fn check_library_name(n: &str) -> Result<(), Invalid> {
    check_look_name(n)?;
    if n == CLASSIC {
        return invalid(format!(
            "look name {n:?} is reserved for the classic layout"
        ));
    }
    Ok(())
}

/// Look names: lowercase letters, digits and `-`, 1..=32 (they're file names).
pub fn check_look_name(n: &str) -> Result<(), Invalid> {
    if n.is_empty()
        || n.len() > 32
        || !n
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return invalid(format!(
            "look name {n:?}: use 1–32 lowercase letters, digits or -"
        ));
    }
    Ok(())
}

fn check_color_name(n: &str) -> Result<(), Invalid> {
    if n.is_empty()
        || n.len() > 32
        || !n
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return invalid(format!(
            "colour name {n:?}: use lowercase letters, digits or _"
        ));
    }
    Ok(())
}

/// Resolve a colour reference against named colours.
pub fn paint(p: &str, colors: &BTreeMap<String, Color>) -> Option<Color> {
    if p.starts_with('#') {
        Color::parse(p)
    } else {
        colors.get(p).copied()
    }
}

/// A colour reference: `#rrggbb`, or a name (checked for shape only; an
/// unknown name draws in the default colour).
fn check_paint(p: &str) -> Result<(), Invalid> {
    if p.starts_with('#') {
        Color::parse(p)
            .map(|_| ())
            .ok_or_else(|| Invalid(format!("colour {p:?}: want #rrggbb")))
    } else {
        check_color_name(p)
    }
}

impl Look {
    pub fn validate(&self) -> Result<(), Invalid> {
        if self.colors.len() > MAX_COLORS {
            return invalid(format!("at most {MAX_COLORS} named colours"));
        }
        for n in self.colors.keys() {
            check_color_name(n)?;
        }
        if let Some(b) = &self.bg {
            check_paint(b)?;
        }
        if self.elements.len() > MAX_ELEMENTS {
            return invalid(format!("at most {MAX_ELEMENTS} elements"));
        }
        if self.stops.len() > MAX_STOPS {
            return invalid(format!("at most {MAX_STOPS} thresholds"));
        }
        for (i, s) in self.stops.iter().enumerate() {
            let n = i + 1;
            check_field_name(&s.field).map_err(|e| Invalid(format!("threshold {n}: {e}")))?;
            if s.min.is_none() && s.max.is_none() {
                return invalid(format!("threshold {n}: give a min, a max or both"));
            }
            if [s.min, s.max].iter().flatten().any(|v| !v.is_finite()) {
                return invalid(format!("threshold {n}: min and max must be numbers"));
            }
            if s.colors.is_empty() || s.colors.len() > MAX_COLORS {
                return invalid(format!("threshold {n}: set 1..={MAX_COLORS} colours"));
            }
            for c in s.colors.keys() {
                check_color_name(c)?;
            }
        }
        let pct = |what: &str, v: f32| {
            if v.is_finite() && (0.0..=100.0).contains(&v) {
                Ok(())
            } else {
                invalid(format!("{what} must be 0..=100 (percent of the key)"))
            }
        };
        for e in &self.elements {
            match e {
                Element::Text {
                    text,
                    y,
                    size,
                    color,
                    ..
                } => {
                    if text.chars().count() > MAX_TEMPLATE_CHARS {
                        return invalid(format!("text over {MAX_TEMPLATE_CHARS} characters"));
                    }
                    check_template(text)?;
                    pct("text y", *y)?;
                    if !(size.is_finite() && (MIN_TEXT_SIZE..=MAX_TEXT_SIZE).contains(size)) {
                        return invalid(format!(
                            "text size must be {MIN_TEXT_SIZE}..={MAX_TEXT_SIZE}"
                        ));
                    }
                    if let Some(c) = color {
                        check_paint(c)?;
                    }
                }
                Element::Bar {
                    value,
                    min,
                    max,
                    y,
                    height,
                    color,
                    track,
                } => {
                    check_field_name(value)?;
                    if !(min.is_finite() && max.is_finite() && min < max) {
                        return invalid("bar min must be below max");
                    }
                    pct("bar y", *y)?;
                    pct("bar height", *height)?;
                    for c in [color, track].into_iter().flatten() {
                        check_paint(c)?;
                    }
                }
                Element::Icon {
                    x, y, size, tint, ..
                } => {
                    pct("icon x", *x)?;
                    pct("icon y", *y)?;
                    pct("icon size", *size)?;
                    if let Some(c) = tint {
                        check_paint(c)?;
                    }
                }
                Element::Graph {
                    value,
                    min,
                    max,
                    points,
                    y,
                    height,
                    color,
                } => {
                    check_field_name(value)?;
                    if [min, max].into_iter().flatten().any(|v| !v.is_finite()) {
                        return invalid("graph min and max must be numbers");
                    }
                    if let (Some(a), Some(b)) = (min, max) {
                        if a >= b {
                            return invalid("graph min must be below max");
                        }
                    }
                    if !(2..=crate::state::HISTORY_LEN as u16).contains(points) {
                        return invalid(format!(
                            "graph points must be 2..={}",
                            crate::state::HISTORY_LEN
                        ));
                    }
                    pct("graph y", *y)?;
                    pct("graph height", *height)?;
                    if let Some(c) = color {
                        check_paint(c)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether it draws a graph (so it changes with the history).
    pub fn has_graph(&self) -> bool {
        self.elements
            .iter()
            .any(|e| matches!(e, Element::Graph { .. }))
    }

    /// The asset ids its icons use.
    pub fn assets(&self) -> impl Iterator<Item = &AssetId> {
        self.elements.iter().filter_map(|e| match e {
            Element::Icon { icon, .. } => icon.as_ref(),
            _ => None,
        })
    }
}

/// Value names: lowercase letters, digits and `_`, 1..=32, starting with a letter.
pub fn check_field_name(n: &str) -> Result<(), Invalid> {
    let mut b = n.bytes();
    let ok = n.len() <= 32
        && b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
    if ok {
        Ok(())
    } else {
        invalid(format!(
            "value name {n:?}: use lowercase letters, digits or _, starting with a letter"
        ))
    }
}

/// The `{name}` / `{name:.N}` parts of a template, in order.
fn placeholders(t: &str) -> Result<Vec<(&str, Option<usize>)>, Invalid> {
    let mut out = vec![];
    let mut rest = t;
    while let Some(i) = rest.find('{') {
        let after = &rest[i + 1..];
        let j = after
            .find('}')
            .ok_or_else(|| Invalid(format!("template {t:?}: a {{ without }}")))?;
        let inner = &after[..j];
        let (name, places) = match inner.split_once(':') {
            None => (inner, None),
            Some((n, f)) => {
                let p = f
                    .strip_prefix('.')
                    .and_then(|d| d.parse::<usize>().ok())
                    .filter(|d| *d <= 6)
                    .ok_or_else(|| {
                        Invalid(format!(
                            "template {t:?}: format {f:?} isn't .0 … .6 (decimal places)"
                        ))
                    })?;
                (n, Some(p))
            }
        };
        check_field_name(name).map_err(|e| Invalid(format!("template {t:?}: {e}")))?;
        out.push((name, places));
        rest = &after[j + 1..];
    }
    Ok(out)
}

/// The value names a template uses.
pub fn template_names(t: &str) -> Vec<String> {
    placeholders(t)
        .map(|p| p.into_iter().map(|(n, _)| n.to_string()).collect())
        .unwrap_or_default()
}

pub fn check_template(t: &str) -> Result<(), Invalid> {
    placeholders(t).map(|_| ())
}

/// Fill in a template. A missing value shows as `–`; `.N` rounds a number
/// (a number-like string too) to N places.
pub fn format_template(t: &str, value: impl Fn(&str) -> Option<StateValue>) -> String {
    let mut out = String::new();
    let mut rest = t;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('}') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let inner = &after[..j];
        let (name, places) = match inner.split_once(':') {
            None => (inner, None),
            Some((n, f)) => (n, f.strip_prefix('.').and_then(|d| d.parse::<usize>().ok())),
        };
        let shown = match (value(name), places) {
            (None, _) => "–".to_string(),
            (Some(v), Some(p)) => match v.as_number() {
                Some(n) => format!("{n:.p$}"),
                None => v.as_text(),
            },
            (Some(v), None) => v.as_text(),
        };
        out.push_str(&shown);
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

fn text(t: &str, y: f32, size: f32, color: Option<&str>) -> Element {
    Element::Text {
        text: t.into(),
        y,
        size,
        color: color.map(Into::into),
        align: Align::Center,
    }
}

fn bar(value: &str, color: &str) -> Element {
    Element::Bar {
        value: value.into(),
        min: 0.0,
        max: 100.0,
        y: bar_y(),
        height: bar_height(),
        color: Some(color.into()),
        track: None,
    }
}

/// The looks every daemon has. A library file with the same name wins.
/// `accent` yellow from `yellow`, red from `red` (a percentage in `field`).
fn warn(field: &str, yellow: f64, red: f64) -> Vec<Stop> {
    let stop = |min: f64, c: [u8; 3]| Stop {
        field: field.into(),
        min: Some(min),
        max: None,
        colors: BTreeMap::from([("accent".to_string(), Color(c))]),
    };
    vec![
        stop(yellow, [0xe0, 0xc0, 0x00]),
        stop(red, [0xe0, 0x30, 0x30]),
    ]
}

pub fn builtin_looks() -> BTreeMap<String, Look> {
    let accent = || BTreeMap::from([("accent".to_string(), Color([0x40, 0xc0, 0x70]))]);
    BTreeMap::from([
        (
            // A title and one big number: `{value}` as pushed.
            "big-number".to_string(),
            Look {
                stops: vec![],
                colors: accent(),
                bg: None,
                elements: vec![
                    text("{title}", 6.0, 15.0, None),
                    text("{value}", 34.0, 30.0, Some("accent")),
                ],
            },
        ),
        (
            // A percentage with a bar: CPU, memory, anything 0..100 in `percent`.
            "meter".to_string(),
            Look {
                colors: accent(),
                bg: None,
                elements: vec![
                    text("{title}", 4.0, 15.0, None),
                    text("{percent:.0}%", 28.0, 26.0, Some("accent")),
                    text("{detail}", 64.0, 12.0, None),
                    bar("percent", "accent"),
                ],
                stops: warn("percent", 75.0, 90.0),
            },
        ),
        (
            // Disk space: the free amount big, the bar shows how full.
            "disk".to_string(),
            Look {
                colors: accent(),
                bg: None,
                elements: vec![
                    text("{title}", 4.0, 15.0, None),
                    text("{free}", 28.0, 22.0, Some("accent")),
                    text("free", 62.0, 12.0, None),
                    bar("used_percent", "accent"),
                ],
                stops: warn("used_percent", 80.0, 90.0),
            },
        ),
        (
            // A percentage over a graph of its last readings.
            "graph".to_string(),
            Look {
                colors: accent(),
                bg: None,
                elements: vec![
                    text("{title}", 4.0, 14.0, None),
                    text("{percent:.0}%", 24.0, 22.0, Some("accent")),
                    Element::Graph {
                        value: "percent".into(),
                        min: Some(0.0),
                        max: Some(100.0),
                        points: 30,
                        y: 60.0,
                        height: 36.0,
                        color: Some("accent".into()),
                    },
                ],
                stops: warn("percent", 75.0, 90.0),
            },
        ),
        (
            // The time big, the date under it.
            "clock".to_string(),
            Look {
                stops: vec![],
                colors: BTreeMap::new(),
                bg: None,
                elements: vec![
                    text("{time}", 22.0, 28.0, None),
                    text("{date}", 64.0, 13.0, None),
                ],
            },
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_library_look_falls_back_to_classic() {
        let lib = builtin_looks();
        let gone = TileLook {
            name: Some("deleted".into()),
            ..Default::default()
        };
        assert_eq!(resolve_look(Some(&gone), Some("meter"), &lib), None);
        let own = TileLook {
            elements: Some(lib["meter"].elements.clone()),
            ..gone
        };
        assert_eq!(
            resolve_look(Some(&own), None, &lib).unwrap().elements,
            lib["meter"].elements
        );
        let meter = TileLook {
            name: Some("meter".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_look(Some(&meter), None, &lib),
            Some(lib["meter"].clone())
        );
    }

    #[test]
    fn a_graph_parses_with_defaults_and_is_checked() {
        let l: Look =
            toml::from_str("[[elements]]\ntype = \"graph\"\nvalue = \"percent\"\n").unwrap();
        assert_eq!(
            l.elements[0],
            Element::Graph {
                value: "percent".into(),
                min: None,
                max: None,
                points: 30,
                y: 60.0,
                height: 36.0,
                color: None,
            }
        );
        assert!(l.has_graph());
        l.validate().unwrap();
        let bad = |e: Element| {
            Look {
                elements: vec![e],
                ..Default::default()
            }
            .validate()
            .is_err()
        };
        let g = |min, max, points| Element::Graph {
            value: "percent".into(),
            min,
            max,
            points,
            y: 0.0,
            height: 50.0,
            color: None,
        };
        assert!(bad(g(Some(5.0), Some(5.0), 30)), "min must be below max");
        assert!(bad(g(None, Some(f64::NAN), 30)));
        assert!(bad(g(None, None, 1)));
        assert!(bad(g(None, None, 121)));
        assert!(!bad(g(Some(0.0), None, 120)));
    }

    #[test]
    fn templates_fill_in_values_and_round_numbers() {
        let v = |n: &str| match n {
            "percent" => Some(StateValue::Number(61.46)),
            "used" => Some(StateValue::Text("9.8 GB".into())),
            "raw" => Some(StateValue::Text("12.345".into())),
            _ => None,
        };
        assert_eq!(format_template("{percent:.0}%", v), "61%");
        assert_eq!(format_template("{percent:.1}", v), "61.5");
        assert_eq!(format_template("{percent}", v), "61.46");
        assert_eq!(format_template("{used} used", v), "9.8 GB used");
        assert_eq!(format_template("{raw:.1}", v), "12.3");
        assert_eq!(format_template("{nope} x", v), "– x");
        assert_eq!(format_template("plain", v), "plain");
        assert!(check_template("{percent:.0}% of {total}").is_ok());
        assert!(check_template("{Percent}").is_err());
        assert!(check_template("{a:%}").is_err());
        assert!(check_template("{a").is_err());
    }

    #[test]
    fn a_tile_overrides_parts_of_a_library_look() {
        let lib = builtin_looks();
        let mut choice = TileLook {
            name: Some("meter".into()),
            ..Default::default()
        };
        choice.colors.insert("accent".into(), Color([255, 0, 0]));
        let l = choice.resolve(lib.get("meter"));
        assert_eq!(l.colors["accent"], Color([255, 0, 0]));
        assert_eq!(l.elements.len(), 4, "elements kept");
        choice.elements = Some(vec![]);
        assert!(choice.resolve(lib.get("meter")).elements.is_empty());
        for (name, look) in &lib {
            look.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn looks_read_naturally_and_validate() {
        let l: Look = toml::from_str(
            r##"
            colors = { accent = "#30c060" }
            bg = "#101010"
            [[elements]]
            type = "text"
            text = "{percent:.0}%"
            y = 30
            size = 26
            color = "accent"
            [[elements]]
            type = "bar"
            value = "percent"
            [[elements]]
            type = "icon"
            size = 40
            "##,
        )
        .unwrap();
        l.validate().unwrap();
        assert!(matches!(l.elements[1], Element::Bar { max, y, .. } if max == 100.0 && y == 84.0));
        let bad = |s: &str| {
            toml::from_str::<Look>(s)
                .map_err(|e| e.to_string())
                .and_then(|l| l.validate().map_err(|e| e.to_string()))
                .is_err()
        };
        assert!(bad(
            "[[elements]]\ntype = \"text\"\ntext = \"x\"\nsize = 200"
        ));
        assert!(bad("[[elements]]\ntype = \"text\"\ntext = \"x\"\ny = 120"));
        assert!(bad(
            "[[elements]]\ntype = \"bar\"\nvalue = \"p\"\nmin = 5\nmax = 5"
        ));
        assert!(bad("[[elements]]\ntype = \"wobble\""));
        assert!(bad("bg = \"Not A Name\""));
        assert!(check_look_name("my-look").is_ok());
        assert!(check_look_name("../x").is_err());
        assert!(check_library_name(CLASSIC).is_err());
        let lib = builtin_looks();
        let classic = TileLook {
            name: Some(CLASSIC.into()),
            ..Default::default()
        };
        assert_eq!(resolve_look(Some(&classic), Some("meter"), &lib), None);
        assert_eq!(
            resolve_look(None, Some("meter"), &lib).as_ref(),
            lib.get("meter")
        );
        assert_eq!(resolve_look(None, None, &lib), None);
    }
}
