//! Switching profiles by the app that has the focus (`[focus]` in
//! `settings.toml`): rules from app name to profile, per deck or for all.

use serde::{Deserialize, Serialize};

use crate::ProfileName;

pub const MAX_FOCUS_RULES: usize = 64;
pub const MAX_APP_CHARS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FocusSettings {
    /// Checked in order; the first that matches the focused app (and the
    /// deck) wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<FocusRule>,
    /// When the focus moves to an app no rule names: switch to this.
    /// `None`: stay on whatever is showing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<ProfileName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusRule {
    /// The program's name without `.exe` (`firefox`, `obs64`); any case.
    pub app: String,
    pub profile: ProfileName,
    /// Only this deck (its id or name). Default: every deck.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck: Option<String>,
}

impl FocusSettings {
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.fallback.is_none()
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.rules.len() > MAX_FOCUS_RULES {
            return Err(format!("at most {MAX_FOCUS_RULES} app rules"));
        }
        for (i, r) in self.rules.iter().enumerate() {
            let app = r.app.trim();
            if app.is_empty() {
                return Err(format!("app rule {}: name the app", i + 1));
            }
            if app.chars().count() > MAX_APP_CHARS || app.chars().any(char::is_control) {
                return Err(format!("app rule {}: {app:?} isn't an app name", i + 1));
            }
            if r.deck.as_deref().is_some_and(|d| d.trim().is_empty()) {
                return Err(format!("app rule {}: empty deck", i + 1));
            }
        }
        Ok(())
    }

    /// The profile deck `deck_id` (named `deck_name`) should show while
    /// `app` has the focus; `None`: leave it.
    pub fn target(
        &self,
        app: &str,
        deck_id: &str,
        deck_name: Option<&str>,
    ) -> Option<&ProfileName> {
        let for_deck = |r: &FocusRule| match r.deck.as_deref().map(str::trim) {
            None => true,
            Some(d) => d == deck_id || deck_name.is_some_and(|n| n.eq_ignore_ascii_case(d)),
        };
        self.rules
            .iter()
            .find(|r| for_deck(r) && same_app(&r.app, app))
            .map(|r| &r.profile)
            .or(self.fallback.as_ref())
    }
}

/// A program path's short name: its file name without a `.exe`.
pub fn app_name(path: &str) -> Option<String> {
    let file = path.rsplit(['/', '\\']).next()?.trim();
    let stem = match file.rsplit_once('.') {
        Some((s, ext)) if !s.is_empty() && ext.eq_ignore_ascii_case("exe") => s,
        _ => file,
    };
    (!stem.is_empty()).then(|| stem.to_string())
}

/// Whether a rule's app name means `app`: the same, ignoring case and a
/// trailing `.exe` on either.
pub fn same_app(rule: &str, app: &str) -> bool {
    let norm = |s: &str| app_name(s).unwrap_or_default().to_lowercase();
    !rule.trim().is_empty() && norm(rule) == norm(app)
}

/// rustdeck's own programs: focusing them (to edit a profile, say) never
/// switches anything.
pub fn is_own_app(app: &str) -> bool {
    [
        "streamdeck-ui",
        "streamdeckd",
        "streamdeck-cli",
        "rustdeck-tray",
    ]
    .iter()
    .any(|o| same_app(o, app))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: &str) -> ProfileName {
        ProfileName::new(n).unwrap()
    }

    #[test]
    fn app_names_are_the_programs_file_name() {
        assert_eq!(
            app_name(r"C:\Program Files\Mozilla Firefox\firefox.exe").as_deref(),
            Some("firefox")
        );
        assert_eq!(
            app_name("/usr/lib/firefox/firefox").as_deref(),
            Some("firefox")
        );
        assert_eq!(app_name("/opt/app/my.tool").as_deref(), Some("my.tool"));
        assert_eq!(app_name(""), None);
        assert!(same_app("Firefox.EXE", "firefox"));
        assert!(same_app("code", "Code"));
        assert!(!same_app("", "code"));
        assert!(!same_app("fire", "firefox"));
        assert!(is_own_app("streamdeck-ui.exe"));
    }

    #[test]
    fn the_first_matching_rule_for_the_deck_wins_else_the_fallback() {
        let f = FocusSettings {
            rules: vec![
                FocusRule {
                    app: "obs64".into(),
                    profile: p("stream"),
                    deck: Some("Left".into()),
                },
                FocusRule {
                    app: "OBS64.exe".into(),
                    profile: p("obs"),
                    deck: None,
                },
            ],
            fallback: None,
        };
        assert_eq!(
            f.target("obs64", "SERIAL1", Some("left")),
            Some(&p("stream"))
        );
        assert_eq!(f.target("obs64", "SERIAL2", None), Some(&p("obs")));
        assert_eq!(f.target("firefox", "SERIAL2", None), None, "stay");
        let f = FocusSettings {
            fallback: Some(p("default")),
            ..f
        };
        assert_eq!(f.target("firefox", "SERIAL2", None), Some(&p("default")));
        f.validate().unwrap();
        let bad = FocusSettings {
            rules: vec![FocusRule {
                app: " ".into(),
                profile: p("x"),
                deck: None,
            }],
            fallback: None,
        };
        assert!(bad.validate().is_err());
    }
}
