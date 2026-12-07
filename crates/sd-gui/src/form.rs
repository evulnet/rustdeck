//! The inspector's editable form for one key, and conversion to/from `Tile`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use sd_proto::rules::Condition;
use sd_proto::{
    Action, AssetId, Color, Content, Crop, Fit, HttpMethod, Label, LabelPosition, PressFeedback,
    Rule, StateValue, Tile, TileId,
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
            KindChoice::Live => "Live data",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionChoice {
    None,
    Command,
    Http,
    Page,
    Back,
    Brightness,
    OpenUrl,
    OpenFile,
    Sequence,
}

impl ActionChoice {
    pub const ALL: [ActionChoice; 9] = [
        ActionChoice::None,
        ActionChoice::Command,
        ActionChoice::Http,
        ActionChoice::Page,
        ActionChoice::Back,
        ActionChoice::Brightness,
        ActionChoice::OpenUrl,
        ActionChoice::OpenFile,
        ActionChoice::Sequence,
    ];
}

/// What one step of a sequence does, as picked in the step's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepChoice {
    Command,
    Http,
    Page,
    Back,
    Brightness,
    Open,
    Wait,
}

impl StepChoice {
    pub const ALL: [StepChoice; 7] = [
        StepChoice::Command,
        StepChoice::Http,
        StepChoice::Page,
        StepChoice::Back,
        StepChoice::Brightness,
        StepChoice::Open,
        StepChoice::Wait,
    ];

    /// The text field's placeholder.
    pub fn hint(self) -> &'static str {
        match self {
            StepChoice::Command => "program arg \"arg with spaces\"",
            StepChoice::Http => "http://host/path",
            StepChoice::Brightness => "10 or -10",
            StepChoice::Open => "https://… or a file path",
            StepChoice::Wait => "ms, e.g. 500",
            StepChoice::Page | StepChoice::Back => "",
        }
    }
}

impl std::fmt::Display for StepChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            StepChoice::Command => "Run",
            StepChoice::Http => "HTTP",
            StepChoice::Page => "Page",
            StepChoice::Back => "Back",
            StepChoice::Brightness => "Brightness",
            StepChoice::Open => "Open",
            StepChoice::Wait => "Wait",
        })
    }
}

/// One step of a sequence, edited on one line. A step with settings this line
/// can't show (a shell, env, headers, a body, a non-default timeout) is kept
/// as it was (`kept`) and shown read-only, so saving never loses them.
#[derive(Debug, Clone, PartialEq)]
pub struct StepForm {
    pub choice: StepChoice,
    /// The command line, URL, brightness step, target or wait (ms).
    pub text: String,
    pub method: HttpMethod,
    pub page: Option<sd_proto::ProfileName>,
    pub kept: Option<Action>,
}

impl Default for StepForm {
    fn default() -> Self {
        StepForm {
            choice: StepChoice::Command,
            text: String::new(),
            method: HttpMethod::Get,
            page: None,
            kept: None,
        }
    }
}

impl StepForm {
    pub fn from_action(a: &Action) -> StepForm {
        let mut f = StepForm::default();
        match a {
            Action::Command {
                argv,
                shell: false,
                cwd: None,
                env,
                timeout_secs: 10,
            } if env.is_empty() => {
                f.text = join_command_line(argv);
            }
            Action::Http {
                method,
                url,
                headers,
                body: None,
                timeout_secs: 10,
            } if headers.is_empty() => {
                f.choice = StepChoice::Http;
                f.method = *method;
                f.text = url.clone();
            }
            Action::Page { profile } => {
                f.choice = StepChoice::Page;
                f.page = Some(profile.clone());
            }
            Action::Back => f.choice = StepChoice::Back,
            Action::Brightness { step } => {
                f.choice = StepChoice::Brightness;
                f.text = step.to_string();
            }
            Action::Open { target } => {
                f.choice = StepChoice::Open;
                f.text = target.clone();
            }
            Action::Wait { ms } => {
                f.choice = StepChoice::Wait;
                f.text = ms.to_string();
            }
            other => {
                f.choice = match other {
                    Action::Http { .. } => StepChoice::Http,
                    _ => StepChoice::Command,
                };
                f.kept = Some(other.clone());
            }
        }
        f
    }

    pub fn to_action(&self, n: usize) -> Result<Action, String> {
        if let Some(k) = &self.kept {
            return Ok(k.clone());
        }
        let t = self.text.trim();
        let num = |what: &str| format!("step {n}: {what}");
        Ok(match self.choice {
            StepChoice::Command => Action::Command {
                argv: split_command_line(t).map_err(|e| num(&e))?,
                shell: false,
                cwd: None,
                env: BTreeMap::new(),
                timeout_secs: 10,
            },
            StepChoice::Http => Action::Http {
                method: self.method,
                url: t.to_string(),
                headers: BTreeMap::new(),
                body: None,
                timeout_secs: 10,
            },
            StepChoice::Page => Action::Page {
                profile: self
                    .page
                    .clone()
                    .ok_or_else(|| num("pick the page (profile) to go to"))?,
            },
            StepChoice::Back => Action::Back,
            StepChoice::Brightness => Action::Brightness {
                step: t
                    .trim_start_matches('+')
                    .parse()
                    .map_err(|_| num("brightness step must be a number like 10 or -10"))?,
            },
            StepChoice::Open => Action::Open {
                target: t.to_string(),
            },
            StepChoice::Wait => Action::Wait {
                ms: t
                    .trim_end_matches("ms")
                    .trim()
                    .parse()
                    .map_err(|_| num("wait must be a whole number of ms"))?,
            },
        })
    }

    /// A short description, for a kept step.
    pub fn summary(&self) -> String {
        match &self.kept {
            Some(Action::Command { argv, .. }) => {
                format!(
                    "run {} (more settings in the profile file)",
                    join_command_line(argv)
                )
            }
            Some(Action::Http { method, url, .. }) => {
                format!("{method} {url} (more settings in the profile file)")
            }
            Some(_) | None => String::new(),
        }
    }
}

pub use sd_proto::cmdline::{join_command_line, split_command_line};

impl std::fmt::Display for ActionChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ActionChoice::None => "No action",
            ActionChoice::Command => "Run a command",
            ActionChoice::Http => "HTTP request",
            ActionChoice::Page => "Go to page (profile)",
            ActionChoice::Back => "Back to the previous page",
            ActionChoice::Brightness => "Brightness up / down",
            ActionChoice::OpenUrl => "Open a URL",
            ActionChoice::OpenFile => "Open a file or folder",
            ActionChoice::Sequence => "Several actions in order",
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
    /// A visual key's image colour (`#rrggbb`); empty = as the image is.
    pub tint: String,
    pub live_id: String,
    /// A live tile's look: a library look, and what the tile overrides.
    pub look: crate::looks::TileLookForm,
    /// A live tile fed by a built-in source (settings, not the profile);
    /// `None`: pushed by other machines.
    pub source: Option<SourceForm>,
    pub label_text: String,
    pub label_size: f32,
    pub label_color: String,
    pub label_pos: LabelPosition,
    pub action: ActionForm,
    /// Runs instead when the key is held (the profile's long-press time).
    pub long_press: ActionForm,
    /// A toggle key: the second state's look and action.
    pub toggle_on: bool,
    pub toggle_image: Option<AssetId>,
    /// Empty = the first state's background.
    pub toggle_bg: String,
    /// Empty = the first state's image colour.
    pub toggle_tint: String,
    /// Empty = the first state's label.
    pub toggle_label: String,
    /// The second label's style as loaded (kept when only its text changes).
    pub toggle_label_style: Option<Label>,
    pub toggle_action: ActionForm,
    pub press: PressChoice,
    /// Milliseconds before the action may run again; empty = the profile's.
    pub cooldown: String,
    /// Live tiles: grey out after this long without a push ("10m", "90s",
    /// "2h"; a bare number is minutes). Empty = never.
    pub stale_after: String,
    /// Live tiles: rules, first match wins.
    pub rules: Vec<RuleForm>,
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
            action: ActionForm::default(),
            long_press: ActionForm::default(),
            toggle_on: false,
            toggle_image: None,
            toggle_bg: String::new(),
            toggle_tint: String::new(),
            tint: String::new(),
            toggle_label: String::new(),
            toggle_label_style: None,
            toggle_action: ActionForm::default(),
            press: PressChoice(None),
            cooldown: String::new(),
            stale_after: String::new(),
            look: Default::default(),
            source: None,
            rules: Vec::new(),
        }
    }
}

/// A rule's condition, as picked in the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondChoice {
    Always,
    Equals,
    Regex,
    Range,
}

impl CondChoice {
    pub const ALL: [CondChoice; 4] = [
        CondChoice::Equals,
        CondChoice::Regex,
        CondChoice::Range,
        CondChoice::Always,
    ];
}

impl std::fmt::Display for CondChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CondChoice::Always => "anything",
            CondChoice::Equals => "equals",
            CondChoice::Regex => "matches regex",
            CondChoice::Range => "number between",
        })
    }
}

/// One rule in the editor: every field as typed.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleForm {
    pub cond: CondChoice,
    /// The `equals` value or the regex.
    pub pattern: String,
    pub min: String,
    pub max: String,
    pub bg: String,
    pub fg: String,
    pub text: String,
    pub icon: Option<AssetId>,
    pub tint: String,
    /// Which value it tests; empty = `value`.
    pub field: String,
    /// Named colours it sets: (name, `#rrggbb`) as typed.
    pub colors: Vec<(String, String)>,
}

impl Default for RuleForm {
    fn default() -> Self {
        RuleForm {
            cond: CondChoice::Equals,
            pattern: String::new(),
            min: String::new(),
            max: String::new(),
            bg: String::new(),
            fg: String::new(),
            text: String::new(),
            icon: None,
            tint: String::new(),
            field: String::new(),
            colors: Default::default(),
        }
    }
}

impl RuleForm {
    pub fn from_rule(r: &Rule) -> RuleForm {
        let c = |c: Option<Color>| c.map(|c| c.to_string()).unwrap_or_default();
        let n = |n: Option<f64>| {
            n.map(|n| StateValue::Number(n).as_text())
                .unwrap_or_default()
        };
        RuleForm {
            cond: match r.condition() {
                Condition::Always => CondChoice::Always,
                Condition::Equals => CondChoice::Equals,
                Condition::Regex => CondChoice::Regex,
                Condition::Range => CondChoice::Range,
            },
            pattern: match (&r.equals, &r.regex) {
                (Some(v), _) => v.as_text(),
                (None, Some(re)) => re.clone(),
                _ => String::new(),
            },
            min: n(r.min),
            max: n(r.max),
            bg: c(r.bg),
            fg: c(r.fg),
            text: r.text.clone().unwrap_or_default(),
            icon: r.icon.clone(),
            tint: c(r.tint),
            field: r.field.clone().unwrap_or_default(),
            colors: r
                .colors
                .iter()
                .map(|(k, v)| (k.clone(), v.to_string()))
                .collect(),
        }
    }

    /// The rule, or a user-facing error. `n` is its 1-based position.
    pub fn to_rule(&self, n: usize) -> Result<Rule, String> {
        let opt_color = |s: &str, what: &str| -> Result<Option<Color>, String> {
            let s = s.trim();
            if s.is_empty() {
                return Ok(None);
            }
            Color::parse(s)
                .map(Some)
                .ok_or_else(|| format!("rule {n}: {what} must be #rrggbb"))
        };
        let num = |s: &str, what: &str| -> Result<Option<f64>, String> {
            let s = s.trim();
            if s.is_empty() {
                return Ok(None);
            }
            s.parse::<f64>()
                .map(Some)
                .map_err(|_| format!("rule {n}: {what} must be a number"))
        };
        let mut r = Rule {
            bg: opt_color(&self.bg, "background")?,
            fg: opt_color(&self.fg, "text colour")?,
            text: (!self.text.is_empty()).then(|| self.text.clone()),
            icon: self.icon.clone(),
            tint: opt_color(&self.tint, "tint")?,
            field: Some(self.field.trim().to_string()).filter(|f| !f.is_empty()),
            colors: Default::default(),
            ..Rule::default()
        };
        for (k, v) in &self.colors {
            let k = k.trim();
            if k.is_empty() {
                continue;
            }
            let c = Color::parse(v.trim())
                .ok_or_else(|| format!("rule {n}: colour {k} must be #rrggbb"))?;
            r.colors.insert(k.to_string(), c);
        }
        match self.cond {
            CondChoice::Always => {}
            CondChoice::Equals => {
                let v = self.pattern.trim();
                r.equals = Some(match v.parse::<f64>() {
                    Ok(x) if x.is_finite() => StateValue::Number(x),
                    _ => StateValue::Text(v.to_string()),
                });
            }
            CondChoice::Regex => r.regex = Some(self.pattern.clone()),
            CondChoice::Range => {
                r.min = num(&self.min, "min")?;
                r.max = num(&self.max, "max")?;
                if r.min.is_none() && r.max.is_none() {
                    return Err(format!("rule {n}: give a min, a max or both"));
                }
            }
        }
        r.validate().map_err(|e| format!("rule {n}: {e}"))?;
        Ok(r)
    }
}

impl TileForm {
    /// The live tile's rules, or the first error.
    pub fn live_rules(&self) -> Result<Vec<Rule>, String> {
        self.rules
            .iter()
            .enumerate()
            .map(|(i, r)| r.to_rule(i + 1))
            .collect()
    }

    /// The built-in source for this tile, with the tile id filled in;
    /// `None`: it's pushed.
    pub fn live_source(&self) -> Result<Option<sd_proto::Source>, String> {
        self.source
            .as_ref()
            .map(|s| {
                SourceForm {
                    tile: self.live_id.clone(),
                    ..s.clone()
                }
                .to_source()
            })
            .transpose()
    }

    /// The library look this tile's source gets by default.
    pub fn source_default_look(&self) -> Option<&'static str> {
        let kind = match self.source.as_ref()?.choice {
            SourceChoice::Http | SourceChoice::Command => return None,
            SourceChoice::Clock => sd_proto::SourceKind::Clock {
                time: None,
                date: None,
            },
            SourceChoice::Cpu => sd_proto::SourceKind::Cpu,
            SourceChoice::Memory => sd_proto::SourceKind::Memory,
            SourceChoice::Gpu => sd_proto::SourceKind::Gpu,
            SourceChoice::GpuMemory => sd_proto::SourceKind::GpuMemory,
            SourceChoice::Disk => sd_proto::SourceKind::Disk { path: None },
        };
        kind.default_look()
    }

    pub fn from_tile(tile: Option<&Tile>) -> TileForm {
        let mut f = TileForm::default();
        let Some(t) = tile else { return f };
        match &t.content {
            Content::Visual {
                image,
                fit,
                bg,
                crop,
                tint,
            } => {
                f.kind = KindChoice::Visual;
                f.image = image.clone();
                f.fit = *fit;
                f.bg = bg.to_string();
                f.crop = *crop;
                f.tint = tint.map(|c| c.to_string()).unwrap_or_default();
            }
            Content::Live {
                id,
                icon,
                bg,
                stale_after_secs,
                rules,
                look,
                tint,
            } => {
                f.kind = KindChoice::Live;
                f.tint = tint.map(|c| c.to_string()).unwrap_or_default();
                f.look = crate::looks::TileLookForm::from_tile_look(look.as_ref());
                f.stale_after = stale_after_secs.map(format_duration).unwrap_or_default();
                f.live_id = id.to_string();
                f.image = icon.clone();
                f.bg = bg.map(|c| c.to_string()).unwrap_or_default();
                f.rules = rules.iter().map(RuleForm::from_rule).collect();
            }
        }
        f.press = PressChoice(t.press_feedback);
        f.cooldown = t.cooldown_ms.map(|c| c.to_string()).unwrap_or_default();
        if let Some(l) = &t.label {
            f.label_text = l.text.clone();
            f.label_size = l.size;
            f.label_color = l.color.to_string();
            f.label_pos = l.position;
        }
        f.action = ActionForm::from_action(t.action.as_ref());
        f.long_press = ActionForm::from_action(t.long_press.as_ref());
        if let Some(tg) = &t.toggle {
            f.toggle_on = true;
            f.toggle_image = tg.image.clone();
            f.toggle_bg = tg.bg.map(|c| c.to_string()).unwrap_or_default();
            f.toggle_tint = tg.tint.map(|c| c.to_string()).unwrap_or_default();
            f.toggle_label = tg
                .label
                .as_ref()
                .map(|l| l.text.clone())
                .unwrap_or_default();
            f.toggle_label_style = tg.label.clone();
            f.toggle_action = ActionForm::from_action(tg.action.as_ref());
        }
        f
    }

    /// Build the tile, or `None` for an empty key. Errors are user-facing.
    pub fn to_tile(&self, key: u8) -> Result<Option<Tile>, String> {
        let content = match self.kind {
            KindChoice::Empty => return Ok(None),
            KindChoice::Visual => Content::Visual {
                image: self.image.clone(),
                fit: self.fit,
                bg: color(&self.bg, "background")?,
                crop: self.crop,
                tint: opt_color(&self.tint, "image colour")?,
            },
            KindChoice::Live => Content::Live {
                id: TileId::new(self.live_id.trim()).map_err(|e| e.to_string())?,
                icon: self.image.clone(),
                bg: opt_color(&self.bg, "background")?,
                stale_after_secs: parse_duration(&self.stale_after)?,
                rules: self.live_rules()?,
                look: self.look.to_tile_look()?,
                tint: opt_color(&self.tint, "icon colour")?,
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
        let action = self.action.to_action()?;
        let cooldown_ms = parse_cooldown(&self.cooldown)?;
        let long_press = self.long_press.to_action()?;
        let toggle = if self.toggle_on {
            let text = self.toggle_label.trim();
            let label = (!text.is_empty()).then(|| -> Result<Label, String> {
                Ok(match &self.toggle_label_style {
                    Some(l) => Label {
                        text: self.toggle_label.clone(),
                        ..l.clone()
                    },
                    None => Label {
                        text: self.toggle_label.clone(),
                        size: self.label_size,
                        color: color(&self.label_color, "label color")?,
                        position: self.label_pos,
                    },
                })
            });
            Some(Box::new(sd_proto::profile::Toggle {
                image: self.toggle_image.clone(),
                bg: opt_color(&self.toggle_bg, "second state background")?,
                label: label.transpose()?,
                action: self.toggle_action.to_action()?,
                tint: opt_color(&self.toggle_tint, "second state image colour")?,
            }))
        } else {
            None
        };
        let tile = Tile {
            key,
            content,
            label,
            action,
            press_feedback: self.press.0,
            cooldown_ms,
            long_press,
            toggle,
        };
        let mut probe = sd_proto::Profile::new(Default::default());
        probe.set_tile(tile.clone());
        probe
            .validate(sd_proto::profile::MAX_KEYS)
            .map_err(|e| e.to_string())?;
        Ok(Some(tile))
    }
}

/// One press action as edited (the key's, or later its long press).
#[derive(Debug, Clone, PartialEq)]
pub struct ActionForm {
    pub choice: ActionChoice,
    /// One argument per line; the first is the program.
    pub argv: String,
    pub shell: bool,
    pub cwd: String,
    pub timeout: String,
    /// Not edited in the GUI; kept so saving doesn't drop it.
    pub env: BTreeMap<String, String>,
    pub method: HttpMethod,
    pub url: String,
    /// `Name: value`, one per line.
    pub headers: String,
    pub body: String,
    pub page: Option<sd_proto::ProfileName>,
    /// Brightness step, e.g. "10" or "-10".
    pub step: String,
    pub target: String,
    pub steps: Vec<StepForm>,
}

impl Default for ActionForm {
    fn default() -> Self {
        ActionForm {
            choice: ActionChoice::None,
            argv: String::new(),
            shell: false,
            cwd: String::new(),
            timeout: "10".into(),
            env: BTreeMap::new(),
            method: HttpMethod::Get,
            url: String::new(),
            headers: String::new(),
            body: String::new(),
            page: None,
            step: "10".into(),
            target: String::new(),
            steps: Vec::new(),
        }
    }
}

impl ActionForm {
    pub fn from_action(a: Option<&Action>) -> ActionForm {
        let mut f = ActionForm::default();
        match a {
            None => {}
            Some(Action::Command {
                argv,
                shell,
                cwd,
                env,
                timeout_secs,
            }) => {
                f.choice = ActionChoice::Command;
                f.argv = argv.join("\n");
                f.shell = *shell;
                f.cwd = cwd
                    .as_ref()
                    .map(|c| c.display().to_string())
                    .unwrap_or_default();
                f.env = env.clone();
                f.timeout = timeout_secs.to_string();
            }
            Some(Action::Http {
                method,
                url,
                headers,
                body,
                timeout_secs,
            }) => {
                f.choice = ActionChoice::Http;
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
            Some(Action::Page { profile }) => {
                f.choice = ActionChoice::Page;
                f.page = Some(profile.clone());
            }
            Some(Action::Back) => f.choice = ActionChoice::Back,
            Some(Action::Brightness { step }) => {
                f.choice = ActionChoice::Brightness;
                f.step = step.to_string();
            }
            Some(Action::Open { target }) => {
                // One action underneath; the inspector shows the right half.
                f.choice = if sd_proto::profile::open_target_is_url(target) {
                    ActionChoice::OpenUrl
                } else {
                    ActionChoice::OpenFile
                };
                f.target = target.clone();
            }
            Some(Action::Sequence { steps }) => {
                f.choice = ActionChoice::Sequence;
                f.steps = steps.iter().map(StepForm::from_action).collect();
            }
            // Only valid inside a sequence; a key can't have one.
            Some(Action::Wait { .. }) => {}
        }
        f
    }

    pub fn to_action(&self) -> Result<Option<Action>, String> {
        let timeout_secs = || {
            self.timeout
                .trim()
                .parse::<u64>()
                .map_err(|_| "timeout must be a whole number of seconds".to_string())
        };
        let a = match self.choice {
            ActionChoice::None => return Ok(None),
            ActionChoice::Command => Action::Command {
                argv: self
                    .argv
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect(),
                shell: self.shell,
                cwd: (!self.cwd.trim().is_empty()).then(|| PathBuf::from(self.cwd.trim())),
                env: self.env.clone(),
                timeout_secs: timeout_secs()?,
            },
            ActionChoice::Http => Action::Http {
                method: self.method,
                url: self.url.trim().to_string(),
                headers: parse_headers(&self.headers)?,
                body: (!self.body.is_empty()).then(|| self.body.clone()),
                timeout_secs: timeout_secs()?,
            },
            ActionChoice::Page => Action::Page {
                profile: self
                    .page
                    .clone()
                    .ok_or("pick the page (profile) to go to")?,
            },
            ActionChoice::Back => Action::Back,
            ActionChoice::Brightness => Action::Brightness {
                step: self
                    .step
                    .trim()
                    .trim_start_matches('+')
                    .parse()
                    .map_err(|_| "brightness step must be a number like 10 or -10".to_string())?,
            },
            ActionChoice::OpenUrl => {
                let t = self.target.trim();
                if !t.is_empty() && !sd_proto::profile::open_target_is_url(t) {
                    return Err(format!(
                        "{t:?} isn't a URL (like https://…); for a file, pick \"Open a file or folder\""
                    ));
                }
                Action::Open {
                    target: t.to_string(),
                }
            }
            ActionChoice::OpenFile => {
                let t = self.target.trim();
                // The daemon opens it, from wherever it was started: a
                // relative path would mean something else there.
                if !t.is_empty()
                    && !sd_proto::profile::open_target_is_url(t)
                    && !std::path::Path::new(t).is_absolute()
                {
                    return Err(format!(
                        "open: {t:?} needs to be a full path (Choose… gives one)"
                    ));
                }
                Action::Open {
                    target: t.to_string(),
                }
            }
            ActionChoice::Sequence => Action::Sequence {
                steps: self
                    .steps
                    .iter()
                    .enumerate()
                    .map(|(i, s)| s.to_action(i + 1))
                    .collect::<Result<_, _>>()?,
            },
        };
        Ok(Some(a))
    }
}

/// A cooldown as typed: empty = none (use the profile's), else whole ms up
/// to an hour.
pub fn parse_cooldown(s: &str) -> Result<Option<u32>, String> {
    let s = s.trim().trim_end_matches("ms").trim();
    if s.is_empty() {
        return Ok(None);
    }
    match s.parse::<u32>() {
        Ok(ms) if ms <= sd_proto::profile::MAX_COOLDOWN_MS => Ok(Some(ms)),
        _ => Err(format!(
            "cooldown must be a whole number of ms, at most {} (one hour)",
            sd_proto::profile::MAX_COOLDOWN_MS
        )),
    }
}

fn color(s: &str, what: &str) -> Result<Color, String> {
    Color::parse(s.trim()).ok_or_else(|| format!("{what} must be #rrggbb"))
}

/// "90s", "10m", "2h", "1d" or a bare number of minutes, as seconds.
/// Empty = none.
pub fn parse_duration(s: &str) -> Result<Option<u32>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let bad = || format!("{s:?}: want a time like 90s, 10m, 2h or 1d (at most a week)");
    let (num, mul) = match s.char_indices().last() {
        Some((i, 's')) => (&s[..i], 1),
        Some((i, 'm')) => (&s[..i], 60),
        Some((i, 'h')) => (&s[..i], 3600),
        Some((i, 'd')) => (&s[..i], 86_400),
        _ => (s, 60),
    };
    let n: u32 = num.trim().parse().map_err(|_| bad())?;
    match n.checked_mul(mul) {
        Some(v) if v > 0 && v <= sd_proto::profile::MAX_STALE_AFTER_SECS => Ok(Some(v)),
        _ => Err(bad()),
    }
}

/// Seconds the shortest way [`parse_duration`] reads back.
pub fn format_duration(secs: u32) -> String {
    match secs {
        s if s.is_multiple_of(86_400) => format!("{}d", s / 86_400),
        s if s.is_multiple_of(3600) => format!("{}h", s / 3600),
        s if s.is_multiple_of(60) => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// Empty = none.
fn opt_color(s: &str, what: &str) -> Result<Option<Color>, String> {
    match s.trim() {
        "" => Ok(None),
        t => color(t, what).map(Some),
    }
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

    #[test]
    fn an_open_action_shows_as_a_url_or_a_file() {
        let file = if cfg!(windows) {
            r"C:\Docs\notes.txt"
        } else {
            "/srv/media/notes.txt"
        };
        for (target, choice) in [
            ("https://example.com", ActionChoice::OpenUrl),
            (file, ActionChoice::OpenFile),
        ] {
            let mut t = sd_proto::Tile::visual(0);
            t.action = Some(Action::Open {
                target: target.into(),
            });
            let f = TileForm::from_tile(Some(&t));
            assert_eq!(f.action.choice, choice, "{target}");
            let back = f.to_tile(0).unwrap().unwrap();
            assert_eq!(back.action, t.action, "{target}");
        }
    }

    fn round_trip(t: Tile) {
        let f = TileForm::from_tile(Some(&t));
        assert_eq!(f.to_tile(t.key).unwrap(), Some(t));
    }

    #[test]
    fn long_press_and_toggle_round_trip() {
        round_trip(Tile {
            label: Some(Label::new("Mic on")),
            action: Some(Action::Command {
                argv: vec!["mute".into()],
                shell: false,
                cwd: None,
                env: Default::default(),
                timeout_secs: 5,
            }),
            long_press: Some(Action::Back),
            toggle: Some(Box::new(sd_proto::profile::Toggle {
                image: Some(AssetId::new(format!("{}.svg", "e".repeat(64))).unwrap()),
                bg: Some(Color([90, 0, 0])),
                label: Some(Label {
                    size: 20.0,
                    ..Label::new("Mic off")
                }),
                action: Some(Action::Open {
                    target: "https://example.com".into(),
                }),
                tint: None,
            })),
            ..Tile::visual(3)
        });
    }

    #[test]
    fn command_lines_split_and_join() {
        let argv = split_command_line(r#"notify-send "Build done" "say \"hi\"" """#).unwrap();
        assert_eq!(argv, ["notify-send", "Build done", "say \"hi\"", ""]);
        assert_eq!(split_command_line(&join_command_line(&argv)).unwrap(), argv);
        assert!(split_command_line("a \"b").is_err());
        assert!(split_command_line("   ").is_err());
    }

    #[test]
    fn sequences_round_trip_and_keep_what_a_line_cant_show() {
        let rich = Action::Http {
            method: HttpMethod::Post,
            url: "http://host/hook".into(),
            headers: [("X-Key".to_string(), "v".to_string())].into(),
            body: Some("{}".into()),
            timeout_secs: 10,
        };
        let a = Action::Sequence {
            steps: vec![
                Action::Command {
                    argv: vec!["notify-send".into(), "Build done".into()],
                    shell: false,
                    cwd: None,
                    env: Default::default(),
                    timeout_secs: 10,
                },
                Action::Wait { ms: 250 },
                Action::Back,
                rich.clone(),
            ],
        };
        let f = ActionForm::from_action(Some(&a));
        assert_eq!(f.choice, ActionChoice::Sequence);
        assert_eq!(f.steps[0].text, "notify-send \"Build done\"");
        assert!(f.steps[3].kept.is_some() && f.steps[3].summary().contains("POST"));
        assert_eq!(f.to_action().unwrap(), Some(a));
        let mut bad = f.clone();
        bad.steps[1].text = "soon".into();
        assert!(bad.to_action().unwrap_err().contains("step 2"));
    }

    #[test]
    fn built_in_actions_round_trip() {
        for action in [
            Action::Page {
                profile: sd_proto::ProfileName::new("media").unwrap(),
            },
            Action::Back,
            Action::Brightness { step: -10 },
            Action::Open {
                target: "https://example.com/dash".into(),
            },
            Action::Command {
                argv: vec!["x".into()],
                shell: false,
                cwd: None,
                env: [("K".to_string(), "v".to_string())].into(),
                timeout_secs: 5,
            },
        ] {
            round_trip(Tile {
                action: Some(action),
                ..Tile::visual(2)
            });
        }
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
                tint: None,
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
            cooldown_ms: Some(1500),
            long_press: None,
            toggle: None,
        });
        round_trip(Tile {
            key: 2,
            content: Content::Live {
                id: TileId::new("nas.disk").unwrap(),
                icon: None,
                bg: None,
                stale_after_secs: None,
                rules: vec![],
                look: None,
                tint: None,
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
            cooldown_ms: None,
            long_press: None,
            toggle: None,
        });
    }

    #[test]
    fn live_rules_round_trip_and_report_errors() {
        round_trip(Tile {
            key: 3,
            content: Content::Live {
                look: None,
                id: TileId::new("svc").unwrap(),
                icon: Some(AssetId::new(format!("{}.jpg", "c".repeat(64))).unwrap()),
                bg: Some(Color([1, 2, 3])),
                stale_after_secs: Some(600),
                rules: vec![
                    Rule {
                        equals: Some(StateValue::Text("ok".into())),
                        bg: Some(Color([0, 160, 0])),
                        ..Rule::default()
                    },
                    Rule {
                        min: Some(0.0),
                        max: Some(10.5),
                        text: Some("LOW".into()),
                        tint: Some(Color([255, 0, 0])),
                        icon: Some(AssetId::new(format!("{}.svg", "b".repeat(64))).unwrap()),
                        ..Rule::default()
                    },
                    Rule {
                        regex: Some("^warn".into()),
                        fg: Some(Color::BLACK),
                        ..Rule::default()
                    },
                    Rule {
                        equals: Some(StateValue::Number(5.0)),
                        ..Rule::default()
                    },
                    Rule::default(),
                ],
                tint: None,
            },
            label: None,
            action: None,
            press_feedback: None,
            cooldown_ms: None,
            long_press: None,
            toggle: None,
        });
        let mut f = TileForm {
            kind: KindChoice::Live,
            live_id: "svc".into(),
            ..TileForm::default()
        };
        f.rules = vec![RuleForm {
            cond: CondChoice::Regex,
            pattern: "(".into(),
            ..RuleForm::default()
        }];
        assert!(f.to_tile(0).unwrap_err().contains("rule 1: bad regex"));
        f.rules = vec![RuleForm {
            cond: CondChoice::Range,
            ..RuleForm::default()
        }];
        assert!(f.to_tile(0).unwrap_err().contains("min, a max"));
        f.rules = vec![RuleForm {
            cond: CondChoice::Always,
            bg: "green".into(),
            ..RuleForm::default()
        }];
        assert!(f.to_tile(0).unwrap_err().contains("background"));
    }

    #[test]
    fn empty_kind_means_no_tile() {
        assert_eq!(TileForm::default().to_tile(0).unwrap(), None);
    }

    #[test]
    fn durations_parse_and_print() {
        assert_eq!(parse_duration(""), Ok(None));
        assert_eq!(parse_duration("10"), Ok(Some(600)), "bare = minutes");
        assert_eq!(parse_duration("90s"), Ok(Some(90)));
        assert_eq!(parse_duration(" 2h "), Ok(Some(7200)));
        assert_eq!(parse_duration("7d"), Ok(Some(604_800)));
        for bad in ["0", "8d", "ten", "5x", "-1m"] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
        for v in [90, 600, 7200, 86_400, 3601] {
            assert_eq!(parse_duration(&format_duration(v)), Ok(Some(v)));
        }
    }

    #[test]
    fn cooldowns_parse() {
        assert_eq!(parse_cooldown(""), Ok(None));
        assert_eq!(parse_cooldown(" 500 "), Ok(Some(500)));
        assert_eq!(parse_cooldown("250ms"), Ok(Some(250)));
        assert!(parse_cooldown("-1").is_err());
        assert!(parse_cooldown("3600001").is_err());
        assert!(parse_cooldown("fast").is_err());
    }

    #[test]
    fn user_errors_are_readable() {
        let f = TileForm {
            kind: KindChoice::Visual,
            bg: "red".into(),
            ..TileForm::default()
        };
        assert!(f.to_tile(0).unwrap_err().contains("#rrggbb"));
        let f = TileForm {
            kind: KindChoice::Live,
            live_id: "bad id".into(),
            ..TileForm::default()
        };
        assert!(f.to_tile(0).is_err());
        let f = TileForm {
            kind: KindChoice::Visual,
            action: ActionForm {
                choice: ActionChoice::Command,
                ..ActionForm::default()
            },
            ..TileForm::default()
        };
        assert!(f.to_tile(0).unwrap_err().contains("argv"));
        let f = TileForm {
            kind: KindChoice::Visual,
            action: ActionForm {
                choice: ActionChoice::Http,
                url: "ftp://x".into(),
                ..ActionForm::default()
            },
            ..TileForm::default()
        };
        assert!(f.to_tile(0).unwrap_err().contains("http"));
        for (choice, bad, why) in [
            (ActionChoice::Page, "", "pick the page"),
            (ActionChoice::Brightness, "lots", "step"),
            (ActionChoice::Brightness, "0", "not 0"),
            (ActionChoice::OpenUrl, "", "open"),
            (ActionChoice::OpenUrl, "notes.txt", "isn't a URL"),
            (ActionChoice::OpenFile, "-rf", "full path"),
            (ActionChoice::OpenFile, "notes.txt", "full path"),
        ] {
            let f = TileForm {
                kind: KindChoice::Visual,
                action: ActionForm {
                    choice,
                    step: bad.into(),
                    target: bad.into(),
                    ..ActionForm::default()
                },
                ..TileForm::default()
            };
            let e = f.to_tile(0).unwrap_err();
            assert!(e.contains(why), "{choice}: {e}");
        }
        assert!(parse_headers("NoColon").is_err());
    }
}

/// What a built-in source reads, as picked in Settings → Sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceChoice {
    Http,
    Command,
    Clock,
    Cpu,
    Memory,
    Gpu,
    GpuMemory,
    Disk,
}

impl SourceChoice {
    pub const ALL: [SourceChoice; 8] = [
        SourceChoice::Http,
        SourceChoice::Command,
        SourceChoice::Clock,
        SourceChoice::Cpu,
        SourceChoice::Memory,
        SourceChoice::Gpu,
        SourceChoice::GpuMemory,
        SourceChoice::Disk,
    ];
}

impl std::fmt::Display for SourceChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SourceChoice::Http => "Fetch a URL (JSON or text)",
            SourceChoice::Command => "Run a command",
            SourceChoice::Clock => "Clock",
            SourceChoice::Cpu => "CPU use",
            SourceChoice::Memory => "Memory use",
            SourceChoice::Gpu => "GPU use",
            SourceChoice::GpuMemory => "GPU memory use",
            SourceChoice::Disk => "Disk free space",
        })
    }
}

/// Where a live tile's values come from, as picked in the inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataChoice {
    /// Other machines push them (LAN API).
    Pushed,
    /// The daemon reads them itself.
    Source(SourceChoice),
}

impl DataChoice {
    pub fn all() -> Vec<DataChoice> {
        std::iter::once(DataChoice::Pushed)
            .chain(SourceChoice::ALL.into_iter().map(DataChoice::Source))
            .collect()
    }
}

impl std::fmt::Display for DataChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DataChoice::Pushed => f.write_str("Pushed by another machine"),
            DataChoice::Source(c) => c.fmt(f),
        }
    }
}

/// A built-in source's fields, as typed.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceForm {
    pub tile: String,
    pub choice: SourceChoice,
    pub url: String,
    /// JSON pointer.
    pub value: String,
    /// `Name: value`, or empty.
    pub header: String,
    pub line: String,
    pub max: String,
    pub time: String,
    pub date: String,
    pub path: String,
    /// Command: the command line (double quotes group words).
    pub command: String,
    pub shell: bool,
    /// Command: seconds before it's killed; empty = the default.
    pub timeout: String,
    pub title: String,
    /// Seconds, or a duration like `5m`; empty = the default.
    pub every: String,
    /// Headers beyond the first, kept from an edited source (CLI-made).
    pub more_headers: std::collections::BTreeMap<String, String>,
    /// HTTP: named values by JSON pointer (kept as loaded for now).
    pub fields: std::collections::BTreeMap<String, String>,
}

impl Default for SourceForm {
    fn default() -> Self {
        SourceForm {
            tile: String::new(),
            choice: SourceChoice::Cpu,
            url: String::new(),
            value: String::new(),
            header: String::new(),
            line: String::new(),
            max: String::new(),
            time: String::new(),
            date: String::new(),
            path: String::new(),
            command: String::new(),
            shell: false,
            timeout: String::new(),
            title: String::new(),
            every: String::new(),
            more_headers: Default::default(),
            fields: Default::default(),
        }
    }
}

impl SourceForm {
    pub fn from_source(s: &sd_proto::Source) -> SourceForm {
        use sd_proto::SourceKind as K;
        let mut f = SourceForm {
            tile: s.tile.to_string(),
            title: s.title.clone().unwrap_or_default(),
            every: s.every_secs.map(|e| e.to_string()).unwrap_or_default(),
            ..Default::default()
        };
        match &s.kind {
            K::Http {
                url,
                value,
                headers,
                line,
                max,
                fields,
            } => {
                f.choice = SourceChoice::Http;
                f.fields = fields.clone();
                f.url = url.clone();
                f.value = value.clone().unwrap_or_default();
                let mut h = headers.clone();
                if let Some((k, v)) = h.pop_first() {
                    f.header = format!("{k}: {v}");
                }
                f.more_headers = h;
                f.line = line.clone().unwrap_or_default();
                f.max = max.map(|m| m.to_string()).unwrap_or_default();
            }
            K::Command {
                argv,
                shell,
                value,
                line,
                max,
                fields,
                timeout_secs,
            } => {
                f.choice = SourceChoice::Command;
                f.command = if *shell {
                    argv.join(" ")
                } else {
                    join_command_line(argv)
                };
                f.shell = *shell;
                f.value = value.clone().unwrap_or_default();
                f.line = line.clone().unwrap_or_default();
                f.max = max.map(|m| m.to_string()).unwrap_or_default();
                f.fields = fields.clone();
                f.timeout = timeout_secs.map(|t| t.to_string()).unwrap_or_default();
            }
            K::Clock { time, date } => {
                f.choice = SourceChoice::Clock;
                f.time = time.clone().unwrap_or_default();
                f.date = date.clone().unwrap_or_default();
            }
            K::Cpu => f.choice = SourceChoice::Cpu,
            K::Memory => f.choice = SourceChoice::Memory,
            K::Gpu => f.choice = SourceChoice::Gpu,
            K::GpuMemory => f.choice = SourceChoice::GpuMemory,
            K::Disk { path } => {
                f.choice = SourceChoice::Disk;
                f.path = path.clone().unwrap_or_default();
            }
        }
        f
    }

    pub fn to_source(&self) -> Result<sd_proto::Source, String> {
        use sd_proto::SourceKind as K;
        let opt = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let tile = sd_proto::TileId::new(self.tile.trim()).map_err(|e| format!("tile id: {e}"))?;
        let max = match opt(&self.max) {
            None => None,
            Some(m) => Some(
                m.parse::<f64>()
                    .map_err(|_| format!("max {m:?} isn't a number"))?,
            ),
        };
        let kind = match self.choice {
            SourceChoice::Command => K::Command {
                argv: if self.shell {
                    vec![self.command.trim().to_string()]
                } else {
                    split_command_line(&self.command)?
                },
                shell: self.shell,
                value: opt(&self.value),
                line: opt(&self.line),
                max,
                fields: self.fields.clone(),
                timeout_secs: match opt(&self.timeout) {
                    None => None,
                    Some(t) => Some(
                        t.parse::<u32>()
                            .map_err(|_| format!("timeout {t:?}: whole seconds"))?,
                    ),
                },
            },
            SourceChoice::Http => {
                let mut headers = self.more_headers.clone();
                if let Some(h) = opt(&self.header) {
                    let (k, v) = h
                        .split_once(':')
                        .ok_or_else(|| format!("header {h:?}: want `Name: value`"))?;
                    headers.insert(k.trim().to_string(), v.trim().to_string());
                }
                K::Http {
                    url: self.url.trim().to_string(),
                    value: opt(&self.value),
                    headers,
                    line: opt(&self.line),
                    max,
                    fields: self.fields.clone(),
                }
            }
            SourceChoice::Clock => K::Clock {
                time: opt(&self.time),
                date: opt(&self.date),
            },
            SourceChoice::Cpu => K::Cpu,
            SourceChoice::Memory => K::Memory,
            SourceChoice::Gpu => K::Gpu,
            SourceChoice::GpuMemory => K::GpuMemory,
            SourceChoice::Disk => K::Disk {
                path: opt(&self.path),
            },
        };
        let every_secs = match self.every.trim() {
            "" => None,
            e => match e.parse::<u32>() {
                Ok(n) => Some(n),
                Err(_) => parse_duration(e)?,
            },
        };
        let s = sd_proto::Source {
            tile,
            kind,
            title: opt(&self.title),
            every_secs,
        };
        s.validate().map_err(|e| e.to_string())?;
        Ok(s)
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn a_source_round_trips_through_the_form() {
        let f = SourceForm {
            tile: "web.count".into(),
            choice: SourceChoice::Http,
            url: " https://example.com/stats ".into(),
            value: "/data/n".into(),
            header: "Authorization: Bearer x".into(),
            max: "100".into(),
            every: "2m".into(),
            ..Default::default()
        };
        let s = f.to_source().unwrap();
        assert_eq!(s.every_secs, Some(120));
        assert!(
            matches!(&s.kind, sd_proto::SourceKind::Http { url, headers, max: Some(m), .. }
            if url == "https://example.com/stats" && headers["Authorization"] == "Bearer x" && *m == 100.0)
        );
        assert_eq!(SourceForm::from_source(&s).to_source().unwrap(), s);

        let cmd = SourceForm {
            tile: "box.temp".into(),
            choice: SourceChoice::Command,
            command: r#"sensors -j "my chip""#.into(),
            value: "/temp".into(),
            timeout: "5".into(),
            ..Default::default()
        };
        let s = cmd.to_source().unwrap();
        assert!(
            matches!(&s.kind, sd_proto::SourceKind::Command { argv, timeout_secs: Some(5), .. }
            if argv == &["sensors", "-j", "my chip"])
        );
        assert_eq!(SourceForm::from_source(&s).to_source().unwrap(), s);
        let piped = SourceForm {
            shell: true,
            command: "df -h / | tail -1".into(),
            ..cmd.clone()
        };
        let s = piped.to_source().unwrap();
        assert!(
            matches!(&s.kind, sd_proto::SourceKind::Command { argv, shell: true, .. } if argv.len() == 1)
        );
        assert_eq!(SourceForm::from_source(&s), piped);

        let cpu = SourceForm {
            tile: "sys.cpu".into(),
            ..Default::default()
        };
        assert_eq!(cpu.to_source().unwrap().kind, sd_proto::SourceKind::Cpu);
        let bad = SourceForm {
            tile: "x".into(),
            choice: SourceChoice::Http,
            url: "example.com".into(),
            ..Default::default()
        };
        assert!(bad.to_source().is_err());
    }
}
