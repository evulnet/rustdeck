//! Live tile state: what network clients push. State only, never actions.

use serde::{Deserialize, Serialize};

use crate::{invalid, Color, Invalid};

pub const MAX_TEXT_CHARS: usize = 64;
pub const MAX_LINES: usize = 4;
/// Base64 image cap (≈1.5 MiB decoded); the HTTP body cap is 2 MiB.
pub const MAX_IMAGE_B64: usize = 2_000_000;

/// A live tile's state: the body of `POST /api/v1/tiles/<id>/state`. Every
/// field is optional; unknown fields are rejected. Each push replaces the
/// tile's state.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TileState {
    /// Base64 PNG/JPEG/GIF (first frame used), fitted with cover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(length(max = 2_000_000)))]
    pub image: Option<String>,
    /// Big text at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(length(max = 64)))]
    pub title: Option<String>,
    /// Lines under the title; two short ones read best.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(length(max = 4)))]
    pub lines: Vec<Line>,
    /// 0.0..=1.0, drawn as a bar along the bottom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(range(min = 0.0, max = 1.0)))]
    pub progress: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<Color>,
    /// The raw value the tile's rules look at (a number or short string),
    /// e.g. `87` or `"degraded"`. Without it, rules look at `title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<crate::StateValue>,
    /// More named values for the tile's look and rules, e.g.
    /// `{"percent": 61, "used": "9.8 GB"}`. Names: lowercase letters, digits
    /// and `_`. At most 16.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "schema",
        schemars(extend(
            "maxProperties" = 16,
            "propertyNames" = { "pattern": "^[a-z][a-z0-9_]{0,31}$" }
        ))
    )]
    pub fields: std::collections::BTreeMap<String, crate::StateValue>,
}

/// At most this many `fields`.
pub const MAX_FIELDS: usize = 16;

/// Readings kept per value for graphs.
pub const HISTORY_LEN: usize = 120;

/// A live tile's recent numeric readings, by value name (`value` and each
/// numeric field), oldest first.
pub type History = std::collections::BTreeMap<String, Vec<f64>>;

/// Add `s`'s numbers to `h`, dropping the oldest past [`HISTORY_LEN`].
pub fn record_history(h: &mut History, s: &TileState) {
    let numbers = s
        .value
        .iter()
        .map(|v| ("value", v))
        .chain(s.fields.iter().map(|(k, v)| (k.as_str(), v)))
        .filter_map(|(k, v)| Some((k, v.as_number()?)));
    for (k, n) in numbers {
        let series = h.entry(k.to_string()).or_default();
        series.push(n);
        if series.len() > HISTORY_LEN {
            let extra = series.len() - HISTORY_LEN;
            series.drain(..extra);
        }
    }
}

/// One line of text, optionally coloured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Line {
    #[cfg_attr(feature = "schema", schemars(length(max = 64)))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
}

impl TileState {
    pub fn validate(&self) -> Result<(), Invalid> {
        if let Some(t) = &self.title {
            if t.chars().count() > MAX_TEXT_CHARS {
                return invalid(format!("title longer than {MAX_TEXT_CHARS} characters"));
            }
        }
        if self.lines.len() > MAX_LINES {
            return invalid(format!("at most {MAX_LINES} lines"));
        }
        if self
            .lines
            .iter()
            .any(|l| l.text.chars().count() > MAX_TEXT_CHARS)
        {
            return invalid(format!("line longer than {MAX_TEXT_CHARS} characters"));
        }
        if let Some(p) = self.progress {
            if !p.is_finite() || !(0.0..=1.0).contains(&p) {
                return invalid("progress must be within 0..=1");
            }
        }
        if let Some(img) = &self.image {
            if img.len() > MAX_IMAGE_B64 {
                return invalid("image too large");
            }
        }
        match &self.value {
            Some(crate::StateValue::Text(t)) if t.chars().count() > MAX_TEXT_CHARS => {
                return invalid(format!("value longer than {MAX_TEXT_CHARS} characters"));
            }
            Some(crate::StateValue::Number(n)) if !n.is_finite() => {
                return invalid("value must be a finite number");
            }
            _ => {}
        }
        if self.fields.len() > MAX_FIELDS {
            return invalid(format!("at most {MAX_FIELDS} fields"));
        }
        for (k, v) in &self.fields {
            crate::look::check_field_name(k)?;
            match v {
                crate::StateValue::Text(t) if t.chars().count() > MAX_TEXT_CHARS => {
                    return invalid(format!("field {k} longer than {MAX_TEXT_CHARS} characters"));
                }
                crate::StateValue::Number(n) if !n.is_finite() => {
                    return invalid(format!("field {k} must be a finite number"));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// A named value for looks and rules: `fields` first, then `value`,
    /// `title`, `line1`…`line4` and `progress` (0..1).
    pub fn lookup(&self, name: &str) -> Option<crate::StateValue> {
        use crate::StateValue as V;
        if let Some(v) = self.fields.get(name) {
            return Some(v.clone());
        }
        match name {
            "value" => self.value.clone(),
            "title" => self.title.clone().map(V::Text),
            "progress" => self.progress.map(|p| V::Number(f64::from(p))),
            _ => {
                let n: usize = name.strip_prefix("line")?.parse().ok()?;
                self.lines
                    .get(n.checked_sub(1)?)
                    .map(|l| V::Text(l.text.clone()))
            }
        }
    }

    /// What the tile's rules match against: `value`, else the title.
    pub fn rule_value(&self) -> Option<crate::StateValue> {
        self.value
            .clone()
            .or_else(|| self.title.clone().map(crate::StateValue::Text))
    }

    /// Value for `{{tile.<field>}}` interpolation in HTTP actions.
    pub fn field(&self, name: &str) -> Option<String> {
        match name {
            "title" => self.title.clone(),
            "value" => self.value.as_ref().map(|v| v.as_text()),
            "progress" => self.progress.map(|p| p.to_string()),
            "bg" => self.bg.map(|c| c.to_string()),
            "fg" => self.fg.map(|c| c.to_string()),
            _ => {
                let idx: usize = name.strip_prefix("lines.")?.parse().ok()?;
                self.lines.get(idx).map(|l| l.text.clone())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StateValue;

    #[test]
    fn history_keeps_the_last_readings_of_each_number() {
        let mut h = History::new();
        for i in 0..(HISTORY_LEN + 5) {
            let mut s = TileState {
                value: Some(StateValue::Number(i as f64)),
                ..Default::default()
            };
            s.fields.insert("percent".into(), StateValue::Number(1.0));
            s.fields
                .insert("detail".into(), StateValue::Text("text".into()));
            record_history(&mut h, &s);
        }
        assert_eq!(h["value"].len(), HISTORY_LEN);
        assert_eq!(h["value"][0], 5.0, "the oldest dropped first");
        assert_eq!(h["percent"].len(), HISTORY_LEN);
        assert!(!h.contains_key("detail"), "text isn't graphed");
    }

    #[test]
    fn parses_and_validates() {
        let s: TileState = serde_json::from_str(
            r##"{"title":"NAS","lines":[{"text":"1.2 TB free","color":"#00ff00"}],"progress":0.4,"bg":"#000000"}"##,
        )
        .unwrap();
        s.validate().unwrap();
        assert_eq!(s.field("lines.0").as_deref(), Some("1.2 TB free"));
        assert_eq!(s.field("progress").as_deref(), Some("0.4"));
        assert_eq!(s.field("lines.9"), None);
        assert_eq!(s.field("nope"), None);
    }

    #[test]
    fn rejects_unknown_fields_and_bad_values() {
        assert!(serde_json::from_str::<TileState>(r#"{"action":"run"}"#).is_err());
        let bad = [
            TileState {
                progress: Some(1.5),
                ..Default::default()
            },
            TileState {
                progress: Some(f32::NAN),
                ..Default::default()
            },
            TileState {
                title: Some("x".repeat(65)),
                ..Default::default()
            },
            TileState {
                lines: vec![
                    Line {
                        text: "a".into(),
                        color: None
                    };
                    5
                ],
                ..Default::default()
            },
        ];
        for s in bad {
            assert!(s.validate().is_err(), "{s:?}");
        }
    }
}
