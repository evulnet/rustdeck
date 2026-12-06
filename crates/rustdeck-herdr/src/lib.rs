//! Turn herdr's agent list into one rustdeck live tile:
//!
//! | color  | when |
//! |--------|------|
//! | red    | an agent is `blocked` (approval or question waiting for you) |
//! | yellow | an agent is `done` (finished, not yet looked at) |
//! | green  | nothing needs you (agents working or idle) |
//! | grey   | herdr is not reachable |
//!
//! The bridge only *reads* herdr (`herdr agent list`) and only *pushes state*
//! to rustdeck. It never sends input to an agent.

use sd_proto::{Color, Line, Rule, StateValue, TileState};
use serde::Deserialize;

pub const GREEN: Color = Color([0x1e, 0x7a, 0x34]);
pub const YELLOW: Color = Color([0xd4, 0xa0, 0x17]);
pub const RED: Color = Color([0xb3, 0x26, 0x1e]);
pub const GREY: Color = Color([0x44, 0x44, 0x44]);

#[derive(Debug, Clone, Deserialize)]
pub struct Agent {
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub agent_status: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub terminal_title_stripped: Option<String>,
    #[serde(default)]
    pub pane_id: Option<String>,
    /// herdr bumps this each time the agent finishes something.
    #[serde(default)]
    pub completion_seq: Option<u64>,
}

impl Agent {
    /// Short name: the working directory's last component, else the title.
    pub fn name(&self) -> String {
        let from_cwd = self.cwd.as_deref().and_then(|c| {
            c.trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        from_cwd
            .or_else(|| self.terminal_title_stripped.clone())
            .unwrap_or_else(|| self.agent.clone())
    }
}

#[derive(Deserialize)]
struct ListReply {
    result: ListResult,
}

#[derive(Deserialize)]
struct ListResult {
    agents: Vec<Agent>,
}

/// Parse the JSON printed by `herdr agent list`.
pub fn parse_agent_list(json: &str) -> Result<Vec<Agent>, String> {
    serde_json::from_str::<ListReply>(json)
        .map(|r| r.result.agents)
        .map_err(|e| format!("unexpected herdr output: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Offline,
    Green,
    Yellow,
    Red,
}

impl Level {
    /// The `value` pushed with the tile, which the tile's rules match on.
    pub fn value(self) -> &'static str {
        match self {
            Level::Offline => "offline",
            Level::Green => "ok",
            Level::Yellow => "done",
            Level::Red => "blocked",
        }
    }
}

/// Rules `setup` puts on the tile: the colours live in the profile, where
/// they can be changed (in the GUI) without touching the bridge.
pub fn default_rules() -> Vec<Rule> {
    let rule = |v: &str, bg: Color, fg: Color| Rule {
        equals: Some(StateValue::Text(v.into())),
        bg: Some(bg),
        fg: Some(fg),
        ..Rule::default()
    };
    vec![
        rule("blocked", RED, Color::WHITE),
        rule("done", YELLOW, Color::BLACK),
        rule("offline", GREY, Color::WHITE),
        Rule {
            bg: Some(GREEN),
            fg: Some(Color::WHITE),
            ..Rule::default()
        },
    ]
}

fn names(agents: &[Agent], status: &str) -> Vec<String> {
    agents
        .iter()
        .filter(|a| a.agent_status == status)
        .map(Agent::name)
        .collect()
}

pub fn level(agents: &[Agent]) -> Level {
    if agents.iter().any(|a| a.agent_status == "blocked") {
        Level::Red
    } else if agents.iter().any(|a| a.agent_status == "done") {
        Level::Yellow
    } else {
        Level::Green
    }
}

fn join_names(mut n: Vec<String>, max: usize) -> String {
    let extra = n.len().saturating_sub(max);
    n.truncate(max);
    let mut s = n.join(", ");
    if extra > 0 {
        s.push_str(&format!(" +{extra}"));
    }
    s
}

/// The tile for a successful `agent list`.
pub fn summarize(agents: &[Agent]) -> TileState {
    let blocked = names(agents, "blocked");
    let done = names(agents, "done");
    let working = agents
        .iter()
        .filter(|a| a.agent_status == "working")
        .count();
    let lvl = level(agents);
    let mut lines = Vec::new();
    match lvl {
        Level::Red => {
            lines.push(Line {
                text: format!("{} blocked", blocked.len()),
                color: None,
            });
            lines.push(Line {
                text: join_names(blocked, 2),
                color: None,
            });
        }
        Level::Yellow => {
            lines.push(Line {
                text: format!("{} done", done.len()),
                color: Some(Color::BLACK),
            });
            lines.push(Line {
                text: join_names(done, 2),
                color: Some(Color::BLACK),
            });
        }
        _ => {
            let text = match (agents.len(), working) {
                (0, _) => "no agents".to_string(),
                (_, 0) => format!("{} idle", agents.len()),
                (_, w) => format!("{w} working"),
            };
            lines.push(Line { text, color: None });
        }
    }
    let (bg, fg) = match lvl {
        Level::Red => (RED, Color::WHITE),
        Level::Yellow => (YELLOW, Color::BLACK),
        _ => (GREEN, Color::WHITE),
    };
    TileState {
        title: Some("herdr".into()),
        lines,
        bg: Some(bg),
        fg: Some(fg),
        progress: None,
        image: None,
        value: Some(StateValue::Text(lvl.value().into())),
        fields: Default::default(),
    }
}

/// The tile when herdr can't be queried.
pub fn offline(reason: &str) -> TileState {
    let short: String = reason.chars().take(20).collect();
    TileState {
        title: Some("herdr".into()),
        lines: vec![
            Line {
                text: "offline".into(),
                color: None,
            },
            Line {
                text: short,
                color: Some(Color([0xaa, 0xaa, 0xaa])),
            },
        ],
        bg: Some(GREY),
        fg: Some(Color::WHITE),
        progress: None,
        image: None,
        value: Some(StateValue::Text(Level::Offline.value().into())),
        fields: Default::default(),
    }
}

/// When each "done" first showed up, so a finish nobody looked at can fade.
/// Keyed by pane and completion number: a new finish starts a new timer.
#[derive(Debug, Default)]
pub struct DoneAges(std::collections::BTreeMap<String, u64>);

impl DoneAges {
    /// Saved ages (pane#completion → unix seconds first seen done), so a
    /// restarted bridge doesn't show an old finish as new. Missing or bad
    /// file: start empty.
    pub fn load(path: &std::path::Path) -> DoneAges {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .map(DoneAges)
            .unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        std::fs::write(path, serde_json::to_string(&self.0)?)
    }

    /// Treat agents that have been `done` for `after` or longer as `idle`, so
    /// the key goes back to green. `after` of zero: never fade.
    pub fn fade(
        &mut self,
        agents: &mut [Agent],
        now: std::time::SystemTime,
        after: std::time::Duration,
    ) -> bool {
        let now = now
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let before = self.0.clone();
        let mut live = std::collections::HashSet::new();
        for a in agents.iter_mut().filter(|a| a.agent_status == "done") {
            let key = format!(
                "{}#{}",
                a.pane_id.as_deref().unwrap_or(&a.agent),
                a.completion_seq.unwrap_or(0)
            );
            let since = *self.0.entry(key.clone()).or_insert(now);
            live.insert(key);
            if !after.is_zero() && now.saturating_sub(since) >= after.as_secs() {
                a.agent_status = "idle".into();
            }
        }
        self.0.retain(|k, _| live.contains(k));
        self.0 != before
    }
}

/// This machine's short host name (`laptop` from `laptop.lan`), for the
/// key's title, so several herdrs on one deck can be told apart.
pub fn machine_name() -> String {
    let raw = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| {
            let out = std::process::Command::new("hostname").output().ok()?;
            String::from_utf8(out.stdout).ok()
        })
        .unwrap_or_default();
    let short = raw.trim().split('.').next().unwrap_or("").to_string();
    if short.is_empty() {
        "herdr".into()
    } else {
        short
    }
}

/// A tile id for this machine: `herdr.<host>`, lowercased, with anything a
/// tile id can't hold dropped.
pub fn default_tile_for(name: &str) -> String {
    let host: String = name
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(40)
        .collect();
    if host.is_empty() {
        "herdr.agents".into()
    } else {
        format!("herdr.{host}")
    }
}

/// Longest title that still reads on a 72-pixel key.
pub const MAX_TITLE_CHARS: usize = 12;

/// `state` with `name` as its title (shortened to fit a key).
pub fn titled(mut state: TileState, name: &str) -> TileState {
    let name = name.trim();
    if !name.is_empty() {
        state.title = Some(name.chars().take(MAX_TITLE_CHARS).collect());
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_done_nobody_looked_at_fades_to_idle_and_a_new_one_starts_over() {
        use std::time::Duration;
        let agent = |seq: u64| Agent {
            agent: "claude".into(),
            agent_status: "done".into(),
            cwd: Some("/src/app".into()),
            terminal_title_stripped: None,
            pane_id: Some("w1:p1".into()),
            completion_seq: Some(seq),
        };
        let mut ages = DoneAges::default();
        let t0 = std::time::SystemTime::now();
        let ten = Duration::from_secs(600);
        let mut a = vec![agent(1)];
        ages.fade(&mut a, t0, ten);
        assert_eq!(level(&a), Level::Yellow);
        let mut a = vec![agent(1)];
        ages.fade(&mut a, t0 + Duration::from_secs(601), ten);
        assert_eq!(level(&a), Level::Green, "faded");
        // The same pane finishing again is a new "done".
        let mut a = vec![agent(2)];
        ages.fade(&mut a, t0 + Duration::from_secs(602), ten);
        assert_eq!(level(&a), Level::Yellow);
        // Zero: never fade.
        let mut a = vec![agent(2)];
        ages.fade(&mut a, t0 + Duration::from_secs(99_999), Duration::ZERO);
        assert_eq!(level(&a), Level::Yellow);
    }

    #[test]
    fn each_machine_gets_its_own_title_and_tile() {
        assert_eq!(default_tile_for("LapTop"), "herdr.laptop");
        assert_eq!(default_tile_for("my box!"), "herdr.mybox");
        assert_eq!(default_tile_for("!!"), "herdr.agents");
        assert!(sd_proto::TileId::new(default_tile_for(&machine_name())).is_ok());
        let s = titled(summarize(&[]), "a-very-long-hostname");
        assert_eq!(s.title.as_deref(), Some("a-very-long-"));
        assert_eq!(titled(offline("x"), " ").title.as_deref(), Some("herdr"));
    }

    fn list(statuses: &[(&str, &str)]) -> Vec<Agent> {
        let agents: Vec<String> = statuses
            .iter()
            .map(|(cwd, st)| {
                format!(
                    r#"{{"agent":"claude","agent_status":"{st}","cwd":"{cwd}","pane_id":"w1:p1"}}"#
                )
            })
            .collect();
        let json = format!(
            r#"{{"id":"cli:agent:list","result":{{"agents":[{}],"type":"agent_list"}}}}"#,
            agents.join(",")
        );
        parse_agent_list(&json).unwrap()
    }

    #[test]
    fn parses_herdr_output_and_ignores_extra_fields() {
        let a = parse_agent_list(
            r#"{"id":"x","result":{"type":"agent_list","agents":[{"agent":"pi","agent_status":"idle","cwd":"/home/u/proj/","revision":3,"focused":true}]}}"#,
        )
        .unwrap();
        assert_eq!(a[0].name(), "proj");
        assert!(parse_agent_list("{}").is_err());
        let w = Agent {
            agent: "x".into(),
            agent_status: "idle".into(),
            cwd: Some(r"C:\src\app".into()),
            terminal_title_stripped: None,
            pane_id: None,
            completion_seq: None,
        };
        assert_eq!(w.name(), "app");
    }

    #[test]
    fn green_when_nothing_needs_you() {
        let s = summarize(&list(&[("/a/one", "working"), ("/a/two", "idle")]));
        assert_eq!(s.bg, Some(GREEN));
        assert_eq!(s.lines[0].text, "1 working");
        assert_eq!(
            summarize(&list(&[("/a/x", "idle")])).lines[0].text,
            "1 idle"
        );
        assert_eq!(summarize(&[]).lines[0].text, "no agents");
        assert_eq!(
            level(&list(&[("/a/u", "unknown")])),
            Level::Green,
            "unknown is not an alarm"
        );
    }

    #[test]
    fn yellow_when_an_agent_finished() {
        let s = summarize(&list(&[("/a/one", "working"), ("/a/dlp", "done")]));
        assert_eq!(s.bg, Some(YELLOW));
        assert_eq!(s.fg, Some(Color::BLACK), "dark text on yellow");
        assert_eq!(s.lines[1].text, "dlp");
    }

    #[test]
    fn red_beats_yellow_and_names_who_is_blocked() {
        let s = summarize(&list(&[
            ("/a/a", "done"),
            ("/a/b", "blocked"),
            ("/a/c", "blocked"),
            ("/a/d", "blocked"),
        ]));
        assert_eq!(s.bg, Some(RED));
        assert_eq!(s.lines[0].text, "3 blocked");
        assert_eq!(s.lines[1].text, "b, c +1");
        s.validate().unwrap();
    }

    #[test]
    fn offline_tile_is_valid() {
        let s = offline("No such file or directory (os error 2)");
        assert_eq!(s.bg, Some(GREY));
        s.validate().unwrap();
    }
}

#[cfg(test)]
mod ages_tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn a_restarted_bridge_remembers_when_it_first_saw_done() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ages.json");
        let agent = || Agent {
            agent: "claude".into(),
            agent_status: "done".into(),
            pane_id: Some("w1:p1".into()),
            completion_seq: Some(7),
            ..serde_json::from_str(r#"{"agent":"x","agent_status":"idle"}"#).unwrap()
        };
        let t0 = SystemTime::now();
        let ten = Duration::from_secs(600);
        let mut ages = DoneAges::load(&file);
        let mut a = vec![agent()];
        assert!(
            ages.fade(&mut a, t0, ten),
            "a new done is a change worth saving"
        );
        ages.save(&file).unwrap();
        // Restart 11 minutes later: already faded.
        let mut ages = DoneAges::load(&file);
        let mut a = vec![agent()];
        assert!(!ages.fade(&mut a, t0 + Duration::from_secs(660), ten));
        assert_eq!(a[0].agent_status, "idle");
        // A broken file just starts over.
        std::fs::write(&file, "nope").unwrap();
        assert_eq!(DoneAges::load(&file).0.len(), 0);
    }
}
