//! Live-tile rules: map a pushed state value to colours, text and an icon.
//!
//! The network only pushes data (`value`, plus optional title/lines); the
//! profile decides what each value looks like. Rules are tried in order and
//! the first match wins:
//!
//! ```toml
//! [[tiles]]
//! key = 4
//! kind = "live"
//! id = "nas.disk"
//! rules = [
//!   { min = 0, max = 10, bg = "#a01010", text = "FULL" },
//!   { regex = "^warn", bg = "#a07010" },
//!   { equals = "ok", icon = "<asset id>", tint = "#20c040" },
//!   { bg = "#202020" },   # no condition: matches anything
//! ]
//! ```

use serde::{Deserialize, Serialize};

use crate::{invalid, AssetId, Color, Invalid};

pub const MAX_RULES: usize = 32;
pub const MAX_PATTERN_CHARS: usize = 256;
/// Compiled-regex size cap (the `regex` crate is linear-time; this bounds memory).
const REGEX_SIZE_LIMIT: usize = 256 * 1024;

/// A pushed value: a number or a short string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum StateValue {
    Number(f64),
    Text(#[cfg_attr(feature = "schema", schemars(length(max = 64)))] String),
}

impl StateValue {
    /// The string a regex or text comparison sees (`5` for 5.0, not `5.0`).
    pub fn as_text(&self) -> String {
        match self {
            StateValue::Text(s) => s.clone(),
            StateValue::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{}", *n as i64),
            StateValue::Number(n) => n.to_string(),
        }
    }

    /// The number a range sees (a numeric string counts).
    pub fn as_number(&self) -> Option<f64> {
        match self {
            StateValue::Number(n) => Some(*n),
            StateValue::Text(s) => s.trim().parse().ok(),
        }
        .filter(|n: &f64| n.is_finite())
    }
}

impl std::fmt::Display for StateValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.as_text())
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    // --- condition: at most one of equals / regex / (min, max); none = always
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<StateValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<String>,
    /// Inclusive lower bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Inclusive upper bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Which value the condition tests (e.g. `percent`). Default: `value`
    /// (or the title when nothing sends a value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    // --- effect
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<Color>,
    /// Text colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<Color>,
    /// Replaces the pushed title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// An image (PNG/JPEG/GIF/SVG asset) drawn on the tile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<AssetId>,
    /// Recolour the icon: its shape (alpha) in this colour, or for an opaque
    /// image, its brightness in this colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<Color>,
    /// Set the look's named colours, e.g. `{ accent = "#e0c000" }`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub colors: std::collections::BTreeMap<String, Color>,
}

/// What a rule's condition is, for editors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Always,
    Equals,
    Regex,
    Range,
}

impl Rule {
    pub fn condition(&self) -> Condition {
        if self.equals.is_some() {
            Condition::Equals
        } else if self.regex.is_some() {
            Condition::Regex
        } else if self.min.is_some() || self.max.is_some() {
            Condition::Range
        } else {
            Condition::Always
        }
    }

    pub fn validate(&self) -> Result<(), Invalid> {
        let kinds = [
            self.equals.is_some(),
            self.regex.is_some(),
            self.min.is_some() || self.max.is_some(),
        ];
        if kinds.iter().filter(|k| **k).count() > 1 {
            return invalid("a rule matches with one of equals, regex or min/max, not several");
        }
        if let Some(StateValue::Text(t)) = &self.equals {
            if t.chars().count() > MAX_PATTERN_CHARS {
                return invalid("equals value too long");
            }
        }
        if let Some(r) = &self.regex {
            if r.chars().count() > MAX_PATTERN_CHARS {
                return invalid(format!("regex longer than {MAX_PATTERN_CHARS} characters"));
            }
            compile(r).map_err(|e| Invalid(format!("bad regex {r:?}: {e}")))?;
        }
        for b in [self.min, self.max].into_iter().flatten() {
            if !b.is_finite() {
                return invalid("min/max must be finite numbers");
            }
        }
        if let (Some(lo), Some(hi)) = (self.min, self.max) {
            if lo > hi {
                return invalid(format!("min {lo} is above max {hi}"));
            }
        }
        if let Some(t) = &self.text {
            if t.chars().count() > crate::state::MAX_TEXT_CHARS {
                return invalid("rule text too long");
            }
        }
        if let Some(f) = &self.field {
            crate::look::check_field_name(f)?;
        }
        if self.colors.len() > crate::look::MAX_COLORS {
            return invalid("too many rule colours");
        }
        for n in self.colors.keys() {
            crate::look::check_field_name(n).map_err(|_| {
                Invalid(format!(
                    "colour name {n:?}: use lowercase letters, digits or _"
                ))
            })?;
        }
        Ok(())
    }

    /// `state` with this rule's colours and text applied (the icon is drawn
    /// by the renderer).
    pub fn apply(&self, state: &crate::TileState) -> crate::TileState {
        let mut s = state.clone();
        if let Some(c) = self.bg {
            s.bg = Some(c);
        }
        if let Some(c) = self.fg {
            s.fg = Some(c);
        }
        if let Some(t) = &self.text {
            s.title = Some(t.clone());
        }
        s
    }

    /// Whether this rule's condition holds for `value`.
    pub fn matches(&self, value: Option<&StateValue>) -> bool {
        match self.condition() {
            Condition::Always => true,
            Condition::Equals => match (value, &self.equals) {
                (Some(StateValue::Number(a)), Some(StateValue::Number(b))) => a == b,
                (Some(v), Some(e)) => v.as_text() == e.as_text(),
                _ => false,
            },
            Condition::Regex => match (value, &self.regex) {
                (Some(v), Some(r)) => compile(r).is_ok_and(|re| re.is_match(&v.as_text())),
                _ => false,
            },
            Condition::Range => value.and_then(StateValue::as_number).is_some_and(|n| {
                self.min.is_none_or(|lo| n >= lo) && self.max.is_none_or(|hi| n <= hi)
            }),
        }
    }
}

fn compile(r: &str) -> Result<regex::Regex, regex::Error> {
    regex::RegexBuilder::new(r)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
}

/// The first rule matching `value`, if any (every rule tests `value`, even
/// one with a `field`: for "try a value" previews).
pub fn first_match<'a>(rules: &'a [Rule], value: Option<&StateValue>) -> Option<&'a Rule> {
    rules.iter().find(|r| r.matches(value))
}

/// The first rule matching `state`: each rule tests its own `field`.
pub fn first_match_state<'a>(
    rules: &'a [Rule],
    state: Option<&crate::TileState>,
) -> Option<&'a Rule> {
    rules.iter().find(|r| {
        let v = state.and_then(|s| match &r.field {
            Some(f) => s.lookup(f),
            None => s.rule_value(),
        });
        r.matches(v.as_ref())
    })
}

pub fn validate_rules(rules: &[Rule]) -> Result<(), Invalid> {
    if rules.len() > MAX_RULES {
        return invalid(format!("at most {MAX_RULES} rules"));
    }
    for (i, r) in rules.iter().enumerate() {
        r.validate()
            .map_err(|e| Invalid(format!("rule {}: {e}", i + 1)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(x: f64) -> StateValue {
        StateValue::Number(x)
    }
    fn s(x: &str) -> StateValue {
        StateValue::Text(x.into())
    }

    #[test]
    fn conditions_match_as_documented() {
        let eq = Rule {
            equals: Some(s("ok")),
            ..Rule::default()
        };
        assert!(eq.matches(Some(&s("ok"))) && !eq.matches(Some(&s("OK"))) && !eq.matches(None));
        let eq5 = Rule {
            equals: Some(n(5.0)),
            ..Rule::default()
        };
        assert!(eq5.matches(Some(&n(5.0))) && eq5.matches(Some(&s("5"))));

        let re = Rule {
            regex: Some("^(warn|err)".into()),
            ..Rule::default()
        };
        assert!(re.matches(Some(&s("error: disk"))) && !re.matches(Some(&s("ok"))));
        assert!(Rule {
            regex: Some("^4\\d\\d$".into()),
            ..Rule::default()
        }
        .matches(Some(&n(404.0))));

        let range = Rule {
            min: Some(0.0),
            max: Some(10.0),
            ..Rule::default()
        };
        assert!(range.matches(Some(&n(0.0))) && range.matches(Some(&n(10.0))));
        assert!(range.matches(Some(&s(" 7.5 "))), "numeric strings count");
        assert!(!range.matches(Some(&n(10.01))) && !range.matches(Some(&s("full"))));
        let open = Rule {
            min: Some(90.0),
            ..Rule::default()
        };
        assert!(open.matches(Some(&n(1e9))) && !open.matches(Some(&n(89.0))));

        assert!(
            Rule::default().matches(None),
            "no condition matches anything"
        );
    }

    #[test]
    fn first_match_wins() {
        let rules = vec![
            Rule {
                max: Some(10.0),
                text: Some("low".into()),
                ..Rule::default()
            },
            Rule {
                max: Some(50.0),
                text: Some("mid".into()),
                ..Rule::default()
            },
            Rule {
                text: Some("else".into()),
                ..Rule::default()
            },
        ];
        let pick = |v: f64| first_match(&rules, Some(&n(v))).and_then(|r| r.text.as_deref());
        assert_eq!(pick(5.0), Some("low"));
        assert_eq!(pick(20.0), Some("mid"));
        assert_eq!(pick(99.0), Some("else"));
        assert_eq!(first_match(&rules[..2], Some(&n(99.0))), None);
    }

    #[test]
    fn validation_catches_mistakes() {
        let both = Rule {
            equals: Some(s("a")),
            regex: Some("b".into()),
            ..Rule::default()
        };
        assert!(both.validate().is_err());
        assert!(Rule {
            regex: Some("(".into()),
            ..Rule::default()
        }
        .validate()
        .unwrap_err()
        .0
        .contains("bad regex"));
        assert!(Rule {
            min: Some(5.0),
            max: Some(1.0),
            ..Rule::default()
        }
        .validate()
        .is_err());
        assert!(Rule {
            min: Some(f64::NAN),
            ..Rule::default()
        }
        .validate()
        .is_err());
        assert!(validate_rules(&vec![Rule::default(); MAX_RULES + 1]).is_err());
    }

    #[test]
    fn toml_reads_naturally() {
        #[derive(Deserialize)]
        struct T {
            rules: Vec<Rule>,
        }
        let t: T = toml::from_str(
            r##"rules = [
                { min = 0, max = 10, bg = "#a01010", text = "FULL" },
                { equals = "ok", tint = "#20c040" },
                { equals = 3 },
                { bg = "#202020" },
            ]"##,
        )
        .unwrap();
        assert_eq!(t.rules[0].condition(), Condition::Range);
        assert_eq!(t.rules[1].equals, Some(s("ok")));
        assert_eq!(t.rules[2].equals, Some(n(3.0)));
        assert_eq!(t.rules[3].condition(), Condition::Always);
        assert!(toml::from_str::<T>("rules = [{ colour = \"#fff\" }]").is_err());
    }

    #[test]
    fn numbers_print_like_people_write_them() {
        assert_eq!(n(5.0).as_text(), "5");
        assert_eq!(n(2.5).as_text(), "2.5");
        assert_eq!(s("x").as_number(), None);
    }
}
