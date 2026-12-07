//! Editing looks: a live tile's choice of look (with its overrides), the
//! library editor on the Looks tab, and the element list both use. Pure form
//! state and conversions, plus the element list's view.

use std::collections::BTreeMap;

use iced::widget::{button, column, container, pick_list, row, slider, text, text_input};
use iced::{Alignment, Element as El, Length};
use sd_proto::look::{template_names, Align, Element, Look, Stop, TileLook, CLASSIC};
use sd_proto::state::History;
use sd_proto::{AssetId, Color, StateValue, TileState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElemKind {
    Text,
    Bar,
    Graph,
    Icon,
}

impl ElemKind {
    pub const ALL: [ElemKind; 4] = [
        ElemKind::Text,
        ElemKind::Bar,
        ElemKind::Graph,
        ElemKind::Icon,
    ];
}

impl std::fmt::Display for ElemKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ElemKind::Text => "Text",
            ElemKind::Bar => "Bar",
            ElemKind::Icon => "Icon",
            ElemKind::Graph => "Graph",
        })
    }
}

/// One element as edited. Positions are sliders (percent of the key), so
/// only the bar's range is typed.
#[derive(Debug, Clone, PartialEq)]
pub struct ElemForm {
    pub kind: ElemKind,
    /// Text: the template. Bar: the value's name.
    pub text: String,
    pub x: f32,
    pub y: f32,
    /// Text: px on a 72 px key. Icon: percent of the key.
    pub size: f32,
    pub height: f32,
    pub min: String,
    pub max: String,
    /// Text and bar colour, icon tint: `#rrggbb`, a colour name, or empty.
    pub color: String,
    pub track: String,
    pub align: Align,
    pub icon: Option<AssetId>,
    /// Graph: how many readings it spans.
    pub points: f32,
}

impl ElemForm {
    pub fn new(kind: ElemKind) -> ElemForm {
        ElemForm::from_element(&match kind {
            ElemKind::Text => Element::Text {
                text: "{value}".into(),
                y: 36.0,
                size: 18.0,
                color: None,
                align: Align::Center,
            },
            ElemKind::Bar => Element::Bar {
                value: "percent".into(),
                min: 0.0,
                max: 100.0,
                y: 84.0,
                height: 11.0,
                color: None,
                track: None,
            },
            ElemKind::Icon => Element::Icon {
                icon: None,
                x: 50.0,
                y: 10.0,
                size: 50.0,
                tint: None,
            },
            ElemKind::Graph => Element::Graph {
                value: "percent".into(),
                min: None,
                max: None,
                points: 30,
                y: 60.0,
                height: 36.0,
                color: None,
            },
        })
    }

    pub fn from_element(e: &Element) -> ElemForm {
        let s = |o: &Option<String>| o.clone().unwrap_or_default();
        let n = |v: f64| StateValue::Number(v).as_text();
        let blank = ElemForm {
            kind: ElemKind::Text,
            text: String::new(),
            x: 50.0,
            y: 0.0,
            size: 14.0,
            height: 11.0,
            min: "0".into(),
            max: "100".into(),
            color: String::new(),
            track: String::new(),
            align: Align::Center,
            icon: None,
            points: 30.0,
        };
        match e {
            Element::Text {
                text,
                y,
                size,
                color,
                align,
            } => ElemForm {
                text: text.clone(),
                y: *y,
                size: *size,
                color: s(color),
                align: *align,
                ..blank
            },
            Element::Bar {
                value,
                min,
                max,
                y,
                height,
                color,
                track,
            } => ElemForm {
                kind: ElemKind::Bar,
                text: value.clone(),
                min: n(*min),
                max: n(*max),
                y: *y,
                height: *height,
                color: s(color),
                track: s(track),
                ..blank
            },
            Element::Icon {
                icon,
                x,
                y,
                size,
                tint,
            } => ElemForm {
                kind: ElemKind::Icon,
                icon: icon.clone(),
                x: *x,
                y: *y,
                size: *size,
                color: s(tint),
                ..blank
            },
            Element::Graph {
                value,
                min,
                max,
                points,
                y,
                height,
                color,
            } => ElemForm {
                kind: ElemKind::Graph,
                text: value.clone(),
                min: min.map(n).unwrap_or_default(),
                max: max.map(n).unwrap_or_default(),
                points: f32::from(*points),
                y: *y,
                height: *height,
                color: s(color),
                ..blank
            },
        }
    }

    /// The element, or a user-facing error; `n` is its 1-based position.
    pub fn to_element(&self, n: usize) -> Result<Element, String> {
        let opt = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let num = |s: &str, what: &str| {
            s.trim()
                .parse::<f64>()
                .map_err(|_| format!("element {n}: {what} must be a number"))
        };
        let opt_num = |s: &str, what: &str| match s.trim() {
            "" => Ok(None),
            t => num(t, what).map(Some),
        };
        let e = match self.kind {
            ElemKind::Text => Element::Text {
                text: self.text.clone(),
                y: self.y,
                size: self.size,
                color: opt(&self.color),
                align: self.align,
            },
            ElemKind::Bar => Element::Bar {
                value: self.text.trim().to_string(),
                min: num(&self.min, "min")?,
                max: num(&self.max, "max")?,
                y: self.y,
                height: self.height,
                color: opt(&self.color),
                track: opt(&self.track),
            },
            ElemKind::Icon => Element::Icon {
                icon: self.icon.clone(),
                x: self.x,
                y: self.y,
                size: self.size,
                tint: opt(&self.color),
            },
            ElemKind::Graph => Element::Graph {
                value: self.text.trim().to_string(),
                min: opt_num(&self.min, "min")?,
                max: opt_num(&self.max, "max")?,
                points: self.points.round().clamp(2.0, 120.0) as u16,
                y: self.y,
                height: self.height,
                color: opt(&self.color),
            },
        };
        Look {
            elements: vec![e.clone()],
            ..Default::default()
        }
        .validate()
        .map_err(|err| format!("element {n}: {err}"))?;
        Ok(e)
    }

    /// The row heading: "Text  {title}".
    pub fn summary(&self) -> String {
        match self.kind {
            ElemKind::Text => self.text.clone(),
            ElemKind::Bar => format!("filled by {}", self.text),
            ElemKind::Graph => format!("{} over its last {:.0} readings", self.text, self.points),
            ElemKind::Icon if self.icon.is_some() => "an image".into(),
            ElemKind::Icon => "the tile's icon".into(),
        }
    }
}

/// Where an element sits on the key, in percent: (left, top, right, bottom).
/// Text and bars span the key's width.
pub fn elem_box(e: &ElemForm) -> (f32, f32, f32, f32) {
    let bottom = |h: f32| (e.y + h).min(100.0);
    match e.kind {
        // A text line is about its size tall (px on a 72 px key).
        ElemKind::Text => (0.0, e.y, 100.0, bottom(e.size / 72.0 * 100.0)),
        ElemKind::Bar | ElemKind::Graph => (0.0, e.y, 100.0, bottom(e.height)),
        ElemKind::Icon => (
            (e.x - e.size / 2.0).max(0.0),
            e.y,
            (e.x + e.size / 2.0).min(100.0),
            bottom(e.size),
        ),
    }
}

/// The element under (`x`, `y`) percent: the one drawn last (on top), with
/// a little slack so thin bars are easy to catch.
pub fn hit(els: &[ElemForm], x: f32, y: f32) -> Option<usize> {
    const SLACK: f32 = 3.0;
    els.iter().rposition(|e| {
        let (l, t, r, b) = elem_box(e);
        x >= l - SLACK && x <= r + SLACK && y >= t - SLACK && y <= b + SLACK
    })
}

/// Move `e`, grabbed when it was at (`x0`, `y0`), by (`dx`, `dy`) percent,
/// to whole percents. An icon moves both ways; a text's horizontal place is
/// its alignment, by which third of the key the pointer is in (`at_x`).
pub fn drag_elem(e: &mut ElemForm, (x0, y0): (f32, f32), (dx, dy): (f32, f32), at_x: f32) {
    let h = (elem_box(e).3 - e.y).max(0.0);
    // Keep it on the key: its top no lower than its height allows.
    e.y = (y0 + dy).round().clamp(0.0, (100.0 - h).max(0.0));
    match e.kind {
        ElemKind::Icon => e.x = (x0 + dx).round().clamp(0.0, 100.0),
        ElemKind::Text => {
            e.align = if at_x < 100.0 / 3.0 {
                Align::Left
            } else if at_x > 200.0 / 3.0 {
                Align::Right
            } else {
                Align::Center
            }
        }
        ElemKind::Bar | ElemKind::Graph => {}
    }
}

pub fn to_elements(els: &[ElemForm]) -> Result<Vec<Element>, String> {
    els.iter()
        .enumerate()
        .map(|(i, e)| e.to_element(i + 1))
        .collect()
}

/// An edit to element `i` of a list.
#[derive(Debug, Clone)]
pub enum ElemEdit {
    Text(String),
    X(f32),
    Y(f32),
    Size(f32),
    Height(f32),
    Points(f32),
    Min(String),
    Max(String),
    Color(String),
    Track(String),
    Align(Align),
    Up,
    Down,
    Remove,
}

pub fn apply_elem_edit(els: &mut Vec<ElemForm>, i: usize, edit: ElemEdit) {
    let n = els.len();
    if i >= n {
        return;
    }
    let e = &mut els[i];
    match edit {
        ElemEdit::Text(v) => e.text = v,
        ElemEdit::X(v) => e.x = v,
        ElemEdit::Y(v) => e.y = v,
        ElemEdit::Size(v) => e.size = v,
        ElemEdit::Height(v) => e.height = v,
        ElemEdit::Points(v) => e.points = v,
        ElemEdit::Min(v) => e.min = v,
        ElemEdit::Max(v) => e.max = v,
        ElemEdit::Color(v) => e.color = v,
        ElemEdit::Track(v) => e.track = v,
        ElemEdit::Align(a) => e.align = a,
        ElemEdit::Up if i > 0 => els.swap(i, i - 1),
        ElemEdit::Down if i + 1 < n => els.swap(i, i + 1),
        ElemEdit::Up | ElemEdit::Down => {}
        ElemEdit::Remove => {
            els.remove(i);
        }
    }
}

/// What a live tile's Look section picked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LookPick {
    /// No choice: the source's default look, else the classic layout.
    #[default]
    Auto,
    /// The classic layout (title, lines, bar), even for a source with a look.
    Classic,
    /// Only the tile's own elements, on no library look.
    Blank,
    Named(String),
}

impl std::fmt::Display for LookPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LookPick::Auto => f.write_str("Automatic"),
            LookPick::Classic => f.write_str("Classic (title, lines, bar)"),
            LookPick::Blank => f.write_str("Own elements only"),
            LookPick::Named(n) => f.write_str(n),
        }
    }
}

/// A live tile's look as edited: a pick plus overrides.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TileLookForm {
    pub pick: LookPick,
    /// Named colours replaced, `#rrggbb` as typed; empty = the look's own.
    pub colors: BTreeMap<String, String>,
    pub bg: String,
    /// The tile's own elements, replacing the look's.
    pub elements: Option<Vec<ElemForm>>,
    /// The tile's own thresholds (kept as loaded; edited in a look file).
    pub stops: Option<Vec<Stop>>,
}

impl TileLookForm {
    pub fn from_tile_look(l: Option<&TileLook>) -> TileLookForm {
        let Some(l) = l else {
            return TileLookForm::default();
        };
        TileLookForm {
            pick: match l.name.as_deref() {
                Some(CLASSIC) => LookPick::Classic,
                Some(n) => LookPick::Named(n.to_string()),
                None => LookPick::Blank,
            },
            colors: l
                .colors
                .iter()
                .map(|(k, v)| (k.clone(), v.to_string()))
                .collect(),
            bg: l.bg.clone().unwrap_or_default(),
            elements: l
                .elements
                .as_ref()
                .map(|e| e.iter().map(ElemForm::from_element).collect()),
            stops: l.stops.clone(),
        }
    }

    pub fn to_tile_look(&self) -> Result<Option<TileLook>, String> {
        let name = match &self.pick {
            LookPick::Auto => return Ok(None),
            LookPick::Classic => {
                return Ok(Some(TileLook {
                    name: Some(CLASSIC.into()),
                    ..Default::default()
                }))
            }
            LookPick::Blank => None,
            LookPick::Named(n) => Some(n.clone()),
        };
        let mut colors = BTreeMap::new();
        for (k, v) in &self.colors {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            let c = Color::parse(v).ok_or_else(|| format!("colour {k}: {v:?} isn't #rrggbb"))?;
            colors.insert(k.clone(), c);
        }
        let l = TileLook {
            stops: self.stops.clone(),
            name,
            colors,
            bg: Some(self.bg.trim().to_string()).filter(|b| !b.is_empty()),
            elements: self.elements.as_deref().map(to_elements).transpose()?,
        };
        l.validate().map_err(|e| format!("look: {e}"))?;
        Ok(Some(l))
    }

    /// The library look this starts from; `auto` is the source's default.
    pub fn base<'a>(&'a self, auto: Option<&'a str>) -> Option<&'a str> {
        match &self.pick {
            LookPick::Named(n) => Some(n),
            LookPick::Auto => auto,
            LookPick::Classic | LookPick::Blank => None,
        }
    }

    /// Before an override: turn "Automatic" into the look it stands for, so
    /// there's something to override.
    pub fn pin(&mut self, auto: Option<&str>) {
        if self.pick == LookPick::Auto {
            self.pick = match auto {
                Some(n) => LookPick::Named(n.to_string()),
                None => LookPick::Blank,
            };
        }
    }
}

/// A free name for a copy of look `base`: `meter-copy`, `meter-copy-2`, …,
/// kept within the 32 characters a look name may have.
pub fn copy_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    (1..)
        .map(|n| {
            let tail = if n == 1 {
                "-copy".to_string()
            } else {
                format!("-copy-{n}")
            };
            let keep = base.len().min(32 - tail.len());
            format!("{}{tail}", base[..keep].trim_end_matches('-'))
        })
        .find(|c| !taken(c))
        .expect("some number is free")
}

/// A library look as edited on the Looks tab.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LookEditor {
    /// The name to save under, as typed.
    pub name: String,
    /// The name it was opened from; `None`: a new look.
    pub loaded: Option<String>,
    /// Named colours: (name, `#rrggbb`) as typed.
    pub colors: Vec<(String, String)>,
    pub bg: String,
    pub elements: Vec<ElemForm>,
    pub stops: Vec<StopForm>,
}

/// One threshold as edited.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StopForm {
    pub field: String,
    pub min: String,
    pub max: String,
    /// (name, `#rrggbb`) as typed.
    pub colors: Vec<(String, String)>,
}

impl StopForm {
    pub fn from_stop(s: &Stop) -> StopForm {
        let n = |v: Option<f64>| {
            v.map(|v| StateValue::Number(v).as_text())
                .unwrap_or_default()
        };
        StopForm {
            field: s.field.clone(),
            min: n(s.min),
            max: n(s.max),
            colors: s
                .colors
                .iter()
                .map(|(k, v)| (k.clone(), v.to_string()))
                .collect(),
        }
    }

    pub fn to_stop(&self, n: usize) -> Result<Stop, String> {
        let num = |s: &str, what: &str| -> Result<Option<f64>, String> {
            match s.trim() {
                "" => Ok(None),
                t => t
                    .parse::<f64>()
                    .map(Some)
                    .map_err(|_| format!("threshold {n}: {what} must be a number")),
            }
        };
        let mut colors = BTreeMap::new();
        for (k, v) in &self.colors {
            let k = k.trim();
            if k.is_empty() {
                continue;
            }
            let c = Color::parse(v.trim())
                .ok_or_else(|| format!("threshold {n}: colour {k} must be #rrggbb"))?;
            colors.insert(k.to_string(), c);
        }
        Ok(Stop {
            field: self.field.trim().to_string(),
            min: num(&self.min, "from")?,
            max: num(&self.max, "below")?,
            colors,
        })
    }
}

/// An edit to threshold `i` of the Looks tab's look.
#[derive(Debug, Clone)]
pub enum StopEdit {
    Field(String),
    Min(String),
    Max(String),
    ColorName(usize, String),
    Color(usize, String),
    ColorAdd,
    ColorRemove(usize),
    Up,
    Down,
    Remove,
}

pub fn apply_stop_edit(stops: &mut Vec<StopForm>, i: usize, edit: StopEdit) {
    let n = stops.len();
    if i >= n {
        return;
    }
    let s = &mut stops[i];
    match edit {
        StopEdit::Field(v) => s.field = v,
        StopEdit::Min(v) => s.min = v,
        StopEdit::Max(v) => s.max = v,
        StopEdit::ColorName(j, v) => {
            if let Some(c) = s.colors.get_mut(j) {
                c.0 = v;
            }
        }
        StopEdit::Color(j, v) => {
            if let Some(c) = s.colors.get_mut(j) {
                c.1 = v;
            }
        }
        StopEdit::ColorAdd => s.colors.push(("accent".into(), "#e03030".into())),
        StopEdit::ColorRemove(j) => {
            if j < s.colors.len() {
                s.colors.remove(j);
            }
        }
        StopEdit::Up if i > 0 => stops.swap(i, i - 1),
        StopEdit::Down if i + 1 < n => stops.swap(i, i + 1),
        StopEdit::Up | StopEdit::Down => {}
        StopEdit::Remove => {
            stops.remove(i);
        }
    }
}

/// "percent from 75 → accent #e0c000; …", for the inspector.
pub fn describe_stops(stops: &[Stop]) -> String {
    stops
        .iter()
        .map(|s| {
            let range = match (s.min, s.max) {
                (Some(a), Some(b)) => format!("{a} to {b}"),
                (Some(a), None) => format!("from {a}"),
                (None, Some(b)) => format!("below {b}"),
                (None, None) => String::new(),
            };
            let cs: Vec<String> = s.colors.iter().map(|(k, v)| format!("{k} {v}")).collect();
            format!("{} {range} → {}", s.field, cs.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

impl LookEditor {
    pub fn open(name: &str, look: &Look) -> LookEditor {
        LookEditor {
            name: name.to_string(),
            loaded: Some(name.to_string()),
            colors: look
                .colors
                .iter()
                .map(|(k, v)| (k.clone(), v.to_string()))
                .collect(),
            bg: look.bg.clone().unwrap_or_default(),
            elements: look.elements.iter().map(ElemForm::from_element).collect(),
            stops: look.stops.iter().map(StopForm::from_stop).collect(),
        }
    }

    pub fn to_look(&self) -> Result<Look, String> {
        let mut colors = BTreeMap::new();
        for (k, v) in &self.colors {
            let k = k.trim();
            if k.is_empty() {
                continue;
            }
            let c = Color::parse(v.trim())
                .ok_or_else(|| format!("colour {k}: {:?} isn't #rrggbb", v.trim()))?;
            colors.insert(k.to_string(), c);
        }
        let l = Look {
            stops: self
                .stops
                .iter()
                .enumerate()
                .map(|(i, s)| s.to_stop(i + 1))
                .collect::<Result<_, _>>()?,
            colors,
            bg: Some(self.bg.trim().to_string()).filter(|b| !b.is_empty()),
            elements: to_elements(&self.elements)?,
        };
        l.validate().map_err(|e| e.to_string())?;
        Ok(l)
    }
}

/// Every value `look` shows, in order: template names and bar values.
pub fn names_in(look: &Look) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in &look.elements {
        let names = match e {
            Element::Text { text, .. } => template_names(text),
            Element::Bar { value, .. } | Element::Graph { value, .. } => vec![value.clone()],
            Element::Icon { .. } => vec![],
        };
        for n in names {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// Values to preview `look` with: `typed` (`name=value, …`), and made-up
/// ones for the rest (numbers where a bar or a `{x:.N}` wants one).
pub fn sample_state(look: &Look, typed: &str) -> TileState {
    let mut s = TileState::default();
    let numeric = |n: &str| {
        look.elements.iter().any(|e| match e {
            Element::Bar { value, .. } | Element::Graph { value, .. } => value == n,
            Element::Text { text, .. } => text.contains(&format!("{{{n}:")),
            Element::Icon { .. } => false,
        })
    };
    for n in names_in(look) {
        let text = |t: &str| StateValue::Text(t.into());
        let v = match n.as_str() {
            "title" => text("Title"),
            // The built-in sources' values, so their looks preview true to life.
            "time" => text("12:34"),
            "date" => text("Sat 5 Dec"),
            "free" => text("120 GB"),
            "used" => text("380 GB"),
            "total" => text("500 GB"),
            "detail" => text("9.8 of 16 GB"),
            "value" => StateValue::Number(42.0),
            _ if n.contains("percent") => StateValue::Number(61.0),
            _ if numeric(&n) => StateValue::Number(42.0),
            _ => StateValue::Text(n.replace('_', " ")),
        };
        s.fields.insert(n, v);
    }
    for (k, v) in parse_samples(typed) {
        s.fields.insert(k, v);
    }
    if let Some(StateValue::Text(t)) = s.fields.remove("title") {
        s.title = Some(t);
    }
    if let Some(v) = s.fields.remove("value") {
        s.value = Some(v);
    }
    s
}

/// A made-up history for previewing `look`'s graphs: each graphed number
/// wanders up to its value in `s`.
pub fn sample_history(look: &Look, s: &TileState) -> History {
    let mut h = History::new();
    for e in &look.elements {
        let Element::Graph { value, points, .. } = e else {
            continue;
        };
        let Some(end) = s.lookup(value).and_then(|v| v.as_number()) else {
            continue;
        };
        let n = usize::from(*points).max(2);
        let series = (0..n)
            .map(|i| {
                let t = i as f64 / (n - 1) as f64;
                // A wave that grows into the value at the right.
                let wobble = (t * 9.0).sin() * 0.25 * (1.0 - t);
                (end * (0.55 + 0.45 * t + wobble)).max(0.0)
            })
            .collect();
        h.insert(value.clone(), series);
    }
    h
}

/// `percent=97, title=RAM` → pairs; numbers where they read as numbers.
pub fn parse_samples(typed: &str) -> Vec<(String, StateValue)> {
    typed
        .split(',')
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            let (k, v) = (k.trim(), v.trim());
            if k.is_empty() {
                return None;
            }
            let v = match v.parse::<f64>() {
                Ok(n) if n.is_finite() => StateValue::Number(n),
                _ => StateValue::Text(v.to_string()),
            };
            Some((k.to_string(), v))
        })
        .collect()
}

/// The element list: each element's fields in a box, with move and remove
/// buttons, and buttons to add one of each kind.
pub fn view_elements<'a, M: Clone + 'a>(
    els: &'a [ElemForm],
    selected: Option<usize>,
    colors: &BTreeMap<String, Color>,
    on: impl Fn(usize, ElemEdit) -> M + Copy + 'a,
    add: impl Fn(ElemKind) -> M + 'a,
) -> El<'a, M> {
    let mut c = column![].spacing(8);
    let field = |label: &'a str, w: El<'a, M>| -> El<'a, M> {
        row![text(label).size(13).width(70), w]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
    };
    let pct = |label: &'a str, v: f32, f: fn(f32) -> ElemEdit, i: usize| -> El<'a, M> {
        field(
            label,
            row![
                slider(0.0..=100.0, v, move |x| on(i, f(x.round()))).width(150),
                text(format!("{v:.0}%")).size(12),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        )
    };
    let paint = |label: &'a str, v: &'a str, hint: &'a str, f: fn(String) -> ElemEdit, i: usize| {
        let sw = sd_proto::look::paint(v.trim(), colors)
            .map(|c| crate::picker::swatch(Some(c), 16.0, None::<M>))
            .unwrap_or_else(|| text("").width(16).into());
        field(
            label,
            row![
                sw,
                text_input(hint, v)
                    .on_input(move |s| on(i, f(s)))
                    .width(120)
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .into(),
        )
    };
    for (i, e) in els.iter().enumerate() {
        let head = row![
            text(format!("{}. {}", i + 1, e.kind)).size(14),
            text(e.summary()).size(12).width(Length::Fill),
            button(text("↑").size(12)).on_press(on(i, ElemEdit::Up)),
            button(text("↓").size(12)).on_press(on(i, ElemEdit::Down)),
            button(text("×").size(12)).on_press(on(i, ElemEdit::Remove)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let mut b = column![head].spacing(6);
        match e.kind {
            ElemKind::Text => {
                b = b
                    .push(field(
                        "Text",
                        text_input("{title}", &e.text)
                            .on_input(move |s| on(i, ElemEdit::Text(s)))
                            .into(),
                    ))
                    .push(pct("Top", e.y, ElemEdit::Y, i))
                    .push(field(
                        "Size",
                        row![
                            slider(6.0..=64.0, e.size, move |x| on(
                                i,
                                ElemEdit::Size(x.round())
                            ))
                            .width(150),
                            text(format!("{:.0}px", e.size)).size(12),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .into(),
                    ))
                    .push(paint("Colour", &e.color, "text colour", ElemEdit::Color, i))
                    .push(field(
                        "Align",
                        pick_list(Align::ALL, Some(e.align), move |a| {
                            on(i, ElemEdit::Align(a))
                        })
                        .into(),
                    ));
            }
            ElemKind::Bar => {
                b = b
                    .push(field(
                        "Value",
                        row![
                            text_input("percent", &e.text)
                                .on_input(move |s| on(i, ElemEdit::Text(s)))
                                .width(120),
                            text("from").size(12),
                            text_input("0", &e.min)
                                .on_input(move |s| on(i, ElemEdit::Min(s)))
                                .width(60),
                            text("to").size(12),
                            text_input("100", &e.max)
                                .on_input(move |s| on(i, ElemEdit::Max(s)))
                                .width(60),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .into(),
                    ))
                    .push(pct("Top", e.y, ElemEdit::Y, i))
                    .push(pct("Height", e.height, ElemEdit::Height, i))
                    .push(paint("Fill", &e.color, "text colour", ElemEdit::Color, i))
                    .push(paint("Track", &e.track, "dark grey", ElemEdit::Track, i));
            }
            ElemKind::Graph => {
                b = b
                    .push(field(
                        "Value",
                        row![
                            text_input("percent", &e.text)
                                .on_input(move |s| on(i, ElemEdit::Text(s)))
                                .width(120),
                            text("from").size(12),
                            text_input("auto", &e.min)
                                .on_input(move |s| on(i, ElemEdit::Min(s)))
                                .width(60),
                            text("to").size(12),
                            text_input("auto", &e.max)
                                .on_input(move |s| on(i, ElemEdit::Max(s)))
                                .width(60),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .into(),
                    ))
                    .push(field(
                        "Readings",
                        row![
                            slider(2.0..=120.0, e.points, move |x| on(
                                i,
                                ElemEdit::Points(x.round())
                            ))
                            .width(150),
                            text(format!("{:.0}", e.points)).size(12),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .into(),
                    ))
                    .push(pct("Top", e.y, ElemEdit::Y, i))
                    .push(pct("Height", e.height, ElemEdit::Height, i))
                    .push(paint("Colour", &e.color, "text colour", ElemEdit::Color, i));
            }
            ElemKind::Icon => {
                b = b
                    .push(pct("Centre", e.x, ElemEdit::X, i))
                    .push(pct("Top", e.y, ElemEdit::Y, i))
                    .push(pct("Size", e.size, ElemEdit::Size, i))
                    .push(paint("Tint", &e.color, "none", ElemEdit::Color, i));
            }
        }
        // The one picked on the preview stands out.
        let picked = selected == Some(i);
        c = c.push(container(b).padding(8).style(move |t: &iced::Theme| {
            let st = container::bordered_box(t);
            if picked {
                st.border(iced::border::width(2).color(t.extended_palette().primary.base.color))
            } else {
                st
            }
        }));
    }
    let mut adds = row![text("Add").size(13)]
        .spacing(6)
        .align_y(Alignment::Center);
    for k in ElemKind::ALL {
        adds = adds.push(button(text(k.to_string()).size(13)).on_press(add(k)));
    }
    c.push(adds).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_get_a_free_name_that_fits() {
        assert_eq!(copy_name("meter", |_| false), "meter-copy");
        let taken = ["meter-copy", "meter-copy-2"];
        assert_eq!(copy_name("meter", |n| taken.contains(&n)), "meter-copy-3");
        let long = "a-very-long-look-name-of-32-char";
        assert_eq!(long.len(), 32);
        let c = copy_name(long, |_| false);
        assert!(c.len() <= 32 && c.ends_with("-copy"), "{c}");
        sd_proto::look::check_look_name(&c).unwrap();
    }
    use sd_proto::look::builtin_looks;

    #[test]
    fn the_preview_picks_the_top_element_and_drags_it_on_the_key() {
        let els: Vec<ElemForm> = builtin_looks()["meter"]
            .elements
            .iter()
            .map(ElemForm::from_element)
            .collect();
        let bar = els.iter().position(|e| e.kind == ElemKind::Bar).unwrap();
        assert_eq!(hit(&els, 50.0, 89.0), Some(bar));
        assert_eq!(hit(&els, 50.0, 2.0), Some(0), "the title");
        let mut e = els[bar].clone();
        // Up by 50: whole percents, and never off the bottom.
        drag_elem(&mut e, (50.0, 84.0), (3.0, -50.4), 53.0);
        assert_eq!(e.y, 34.0);
        drag_elem(&mut e, (50.0, 84.0), (0.0, 40.0), 50.0);
        assert_eq!(e.y, 100.0 - e.height);
        // An icon moves sideways too; a text's side is its alignment.
        let mut icon = ElemForm::new(ElemKind::Icon);
        drag_elem(&mut icon, (50.0, 10.0), (-20.0, 5.0), 30.0);
        assert_eq!((icon.x, icon.y), (30.0, 15.0));
        let mut t = els[0].clone();
        let ty = t.y;
        drag_elem(&mut t, (50.0, ty), (0.0, 0.0), 90.0);
        assert_eq!(t.align, Align::Right);
    }

    #[test]
    fn library_looks_round_trip_through_the_editor() {
        for (name, look) in builtin_looks() {
            let ed = LookEditor::open(&name, &look);
            assert_eq!(ed.to_look().unwrap(), look, "{name}");
        }
    }

    #[test]
    fn a_tile_look_round_trips_and_auto_pins_to_the_source_default() {
        assert_eq!(TileLookForm::default().to_tile_look().unwrap(), None);
        let tl = TileLook {
            stops: None,
            name: Some("meter".into()),
            colors: BTreeMap::from([("accent".to_string(), Color([1, 2, 3]))]),
            bg: None,
            elements: Some(builtin_looks()["disk"].elements.clone()),
        };
        let f = TileLookForm::from_tile_look(Some(&tl));
        assert_eq!(f.to_tile_look().unwrap(), Some(tl));
        let classic = TileLookForm {
            pick: LookPick::Classic,
            ..Default::default()
        };
        assert_eq!(
            classic.to_tile_look().unwrap().unwrap().name.as_deref(),
            Some(CLASSIC)
        );
        let mut f = TileLookForm::default();
        f.pin(Some("meter"));
        assert_eq!(f.pick, LookPick::Named("meter".into()));
        let mut f = TileLookForm::default();
        f.pin(None);
        assert_eq!(f.pick, LookPick::Blank);
        let bad = TileLookForm {
            pick: LookPick::Named("meter".into()),
            colors: BTreeMap::from([("accent".to_string(), "red".to_string())]),
            ..Default::default()
        };
        assert!(bad.to_tile_look().is_err());
    }

    #[test]
    fn samples_fill_every_value_and_typed_ones_win() {
        let lib = builtin_looks();
        let s = sample_state(&lib["meter"], "percent=97, detail=9.8 of 16 GB");
        assert_eq!(s.title.as_deref(), Some("Title"));
        assert_eq!(s.fields["percent"], StateValue::Number(97.0));
        assert_eq!(s.fields["detail"], StateValue::Text("9.8 of 16 GB".into()));
        let d = sample_state(&lib["disk"], "");
        assert_eq!(d.fields["used_percent"], StateValue::Number(61.0));
        assert_eq!(d.fields["free"], StateValue::Text("120 GB".into()));
        let mut odd = lib["big-number"].clone();
        odd.elements.push(Element::Text {
            text: "{queue_len}".into(),
            y: 0.0,
            size: 10.0,
            color: None,
            align: Align::Left,
        });
        let o = sample_state(&odd, "");
        assert_eq!(o.value, Some(StateValue::Number(42.0)));
        assert_eq!(o.fields["queue_len"], StateValue::Text("queue len".into()));
    }

    #[test]
    fn element_edits_move_and_remove() {
        let mut els = vec![ElemForm::new(ElemKind::Text), ElemForm::new(ElemKind::Bar)];
        apply_elem_edit(&mut els, 1, ElemEdit::Up);
        assert_eq!(els[0].kind, ElemKind::Bar);
        apply_elem_edit(&mut els, 0, ElemEdit::Min("x".into()));
        assert!(to_elements(&els).is_err());
        apply_elem_edit(&mut els, 0, ElemEdit::Remove);
        assert_eq!(els.len(), 1);
        assert!(to_elements(&els).is_ok());
    }
}
