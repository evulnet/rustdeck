//! The inspector's editable form for one key, and conversion to/from `Tile`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use sd_proto::{
    Action, AssetId, Color, Content, Crop, Fit, HttpMethod, Label, LabelPosition, PressFeedback,
    Tile, TileId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindChoice {
    Empty,
    Visual,
    Live,
}

impl KindChoice {
    pub const ALL: [KindChoice; 3] = [KindChoice::Empty, KindChoice::Visual, KindChoice::Live];
}

impl std::fmt::Display for KindChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            KindChoice::Empty => "Empty",
            KindChoice::Visual => "Image / color",
            KindChoice::Live => "Live (network state)",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionChoice {
    None,
    Command,
    Http,
}

impl ActionChoice {
    pub const ALL: [ActionChoice; 3] = [
        ActionChoice::None,
        ActionChoice::Command,
        ActionChoice::Http,
    ];
}

impl std::fmt::Display for ActionChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ActionChoice::None => "No action",
            ActionChoice::Command => "Run a command",
            ActionChoice::Http => "HTTP request",
        })
    }
}

/// A key's press feedback in the inspector: the profile's, or an override.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PressChoice(pub Option<PressFeedback>);

impl PressChoice {
    pub fn all() -> Vec<PressChoice> {
        std::iter::once(PressChoice(None))
            .chain(PressFeedback::ALL.map(|f| PressChoice(Some(f))))
            .collect()
    }
}

impl std::fmt::Display for PressChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            None => f.write_str("profile default"),
            Some(p) => p.fmt(f),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TileForm {
    pub kind: KindChoice,
    pub image: Option<AssetId>,
    pub fit: Fit,
    pub bg: String,
    pub crop: Option<Crop>,
    pub live_id: String,
    pub label_text: String,
    pub label_size: f32,
    pub label_color: String,
    pub label_pos: LabelPosition,
    pub action: ActionChoice,
    /// One argument per line; the first is the program.
    pub argv: String,
    pub shell: bool,
    pub cwd: String,
    pub timeout: String,
    pub method: HttpMethod,
    pub url: String,
    /// `Name: value`, one per line.
    pub headers: String,
    pub body: String,
    pub press: PressChoice,
}

impl Default for TileForm {
    fn default() -> Self {
        TileForm {
            kind: KindChoice::Empty,
            image: None,
            fit: Fit::Cover,
            bg: "#000000".into(),
            crop: None,
            live_id: String::new(),
            label_text: String::new(),
            label_size: 14.0,
            label_color: "#ffffff".into(),
            label_pos: LabelPosition::Bottom,
            action: ActionChoice::None,
            argv: String::new(),
            shell: false,
            cwd: String::new(),
            timeout: "10".into(),
            method: HttpMethod::Get,
            url: String::new(),
            headers: String::new(),
            body: String::new(),
            press: PressChoice(None),
        }
    }
}

impl TileForm {
    pub fn from_tile(tile: Option<&Tile>) -> TileForm {
        let mut f = TileForm::default();
        let Some(t) = tile else { return f };
        match &t.content {
            Content::Visual {
                image,
                fit,
                bg,
                crop,
            } => {
                f.kind = KindChoice::Visual;
                f.image = image.clone();
                f.fit = *fit;
                f.bg = bg.to_string();
                f.crop = *crop;
            }
            Content::Live { id } => {
                f.kind = KindChoice::Live;
                f.live_id = id.to_string();
            }
        }
        f.press = PressChoice(t.press_feedback);
        if let Some(l) = &t.label {
            f.label_text = l.text.clone();
            f.label_size = l.size;
            f.label_color = l.color.to_string();
            f.label_pos = l.position;
        }
        match &t.action {
            None => {}
            Some(Action::Command {
                argv,
                shell,
                cwd,
                timeout_secs,
                ..
            }) => {
                f.action = ActionChoice::Command;
                f.argv = argv.join("\n");
                f.shell = *shell;
                f.cwd = cwd
                    .as_ref()
                    .map(|c| c.display().to_string())
                    .unwrap_or_default();
                f.timeout = timeout_secs.to_string();
            }
            Some(Action::Http {
                method,
                url,
                headers,
                body,
                timeout_secs,
            }) => {
                f.action = ActionChoice::Http;
                f.method = *method;
                f.url = url.clone();
                f.headers = headers
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                f.body = body.clone().unwrap_or_default();
                f.timeout = timeout_secs.to_string();
            }
        }
        f
    }

    /// Build the tile, or `None` for an empty key. Errors are user-facing.
    /// `keep_env` carries over environment variables the form doesn't edit.
    pub fn to_tile(
        &self,
        key: u8,
        keep_env: BTreeMap<String, String>,
    ) -> Result<Option<Tile>, String> {
        let content = match self.kind {
            KindChoice::Empty => return Ok(None),
            KindChoice::Visual => Content::Visual {
                image: self.image.clone(),
                fit: self.fit,
                bg: color(&self.bg, "background")?,
                crop: self.crop,
            },
            KindChoice::Live => Content::Live {
                id: TileId::new(self.live_id.trim()).map_err(|e| e.to_string())?,
            },
        };
        let label = (!self.label_text.trim().is_empty()).then(|| -> Result<Label, String> {
            Ok(Label {
                text: self.label_text.clone(),
                size: self.label_size,
                color: color(&self.label_color, "label color")?,
                position: self.label_pos,
            })
        });
        let label = label.transpose()?;
        let timeout_secs = || {
            self.timeout
                .trim()
                .parse::<u64>()
                .map_err(|_| "timeout must be a number of seconds".to_string())
        };
        let action = match self.action {
            ActionChoice::None => None,
            ActionChoice::Command => Some(Action::Command {
                argv: self
                    .argv
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect(),
                shell: self.shell,
                cwd: (!self.cwd.trim().is_empty()).then(|| PathBuf::from(self.cwd.trim())),
                env: keep_env,
                timeout_secs: timeout_secs()?,
            }),
            ActionChoice::Http => Some(Action::Http {
                method: self.method,
                url: self.url.trim().to_string(),
                headers: parse_headers(&self.headers)?,
                body: (!self.body.is_empty()).then(|| self.body.clone()),
                timeout_secs: timeout_secs()?,
            }),
        };
        let tile = Tile {
            key,
            content,
            label,
            action,
            press_feedback: self.press.0,
        };
        let mut probe = sd_proto::Profile::new(Default::default());
        probe.set_tile(tile.clone());
        probe
            .validate(sd_proto::profile::MAX_KEYS)
            .map_err(|e| e.to_string())?;
        Ok(Some(tile))
    }
}

fn color(s: &str, what: &str) -> Result<Color, String> {
    Color::parse(s.trim()).ok_or_else(|| format!("{what} must be #rrggbb"))
}

pub fn parse_headers(s: &str) -> Result<BTreeMap<String, String>, String> {
    let mut m = BTreeMap::new();
    for line in s.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (k, v) = line
            .split_once(':')
            .ok_or_else(|| format!("header {line:?} needs `Name: value`"))?;
        m.insert(k.trim().to_string(), v.trim().to_string());
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(t: Tile) {
        let f = TileForm::from_tile(Some(&t));
        let env = match &t.action {
            Some(Action::Command { env, .. }) => env.clone(),
            _ => BTreeMap::new(),
        };
        assert_eq!(f.to_tile(t.key, env).unwrap(), Some(t));
    }

    #[test]
    fn round_trips_visual_live_and_actions() {
        round_trip(Tile {
            key: 1,
            content: Content::Visual {
                image: Some(AssetId::new(format!("{}.png", "a".repeat(64))).unwrap()),
                fit: Fit::Contain,
                bg: Color([1, 2, 3]),
                crop: Some(Crop {
                    x: 0.1,
                    y: 0.2,
                    w: 0.3,
                    h: 0.3,
                }),
            },
            label: Some(Label {
                text: "Hi".into(),
                size: 18.0,
                color: Color([9, 9, 9]),
                position: LabelPosition::Top,
            }),
            action: Some(Action::Command {
                argv: vec!["notify-send".into(), "hello world".into()],
                shell: false,
                cwd: Some("/tmp".into()),
                env: [("A".to_string(), "b".to_string())].into(),
                timeout_secs: 7,
            }),
            press_feedback: Some(sd_proto::PressFeedback::ZoomOut),
        });
        round_trip(Tile {
            key: 2,
            content: Content::Live {
                id: TileId::new("nas.disk").unwrap(),
            },
            label: None,
            action: Some(Action::Http {
                method: HttpMethod::Post,
                url: "http://ha.lan/x".into(),
                headers: [("Authorization".to_string(), "Bearer t".to_string())].into(),
                body: Some("{\"v\":\"{{tile.title}}\"}".into()),
                timeout_secs: 10,
            }),
            press_feedback: None,
        });
    }

    #[test]
    fn empty_kind_means_no_tile() {
        assert_eq!(
            TileForm::default().to_tile(0, BTreeMap::new()).unwrap(),
            None
        );
    }

    #[test]
    fn user_errors_are_readable() {
        let f = TileForm {
            kind: KindChoice::Visual,
            bg: "red".into(),
            ..TileForm::default()
        };
        assert!(f
            .to_tile(0, BTreeMap::new())
            .unwrap_err()
            .contains("#rrggbb"));
        let f = TileForm {
            kind: KindChoice::Live,
            live_id: "bad id".into(),
            ..TileForm::default()
        };
        assert!(f.to_tile(0, BTreeMap::new()).is_err());
        let f = TileForm {
            kind: KindChoice::Visual,
            action: ActionChoice::Command,
            ..TileForm::default()
        };
        assert!(f.to_tile(0, BTreeMap::new()).unwrap_err().contains("argv"));
        let f = TileForm {
            kind: KindChoice::Visual,
            action: ActionChoice::Http,
            url: "ftp://x".into(),
            ..TileForm::default()
        };
        assert!(f.to_tile(0, BTreeMap::new()).unwrap_err().contains("http"));
        assert!(parse_headers("NoColon").is_err());
    }
}
