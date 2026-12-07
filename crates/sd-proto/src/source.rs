//! Built-in data sources: the daemon itself feeds a live tile, by polling a
//! URL or reading the clock or this machine's CPU, memory, GPU or disk. Configured
//! locally only (settings / IPC), never over the LAN API: a source makes the
//! daemon send requests, so a token holder mustn't be able to add one.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{invalid, Invalid, TileId};

/// At most this many sources.
pub const MAX_SOURCES: usize = 32;
/// Shortest poll interval, for HTTP sources (seconds).
pub const MIN_HTTP_EVERY_SECS: u32 = 5;
/// Longest poll interval (a day).
pub const MAX_EVERY_SECS: u32 = 86_400;
/// Longest title, line template or time format.
pub const MAX_SOURCE_TEXT: usize = 64;
/// At most this many HTTP headers.
pub const MAX_SOURCE_HEADERS: usize = 16;
/// Shortest interval for command sources (seconds).
pub const MIN_COMMAND_EVERY_SECS: u32 = 2;
/// Longest a command may run before it's killed (seconds).
pub const MAX_COMMAND_TIMEOUT_SECS: u32 = 60;
pub const DEFAULT_COMMAND_TIMEOUT_SECS: u32 = 10;
/// At most this many words in a command, each at most 1024 characters.
pub const MAX_COMMAND_ARGS: usize = 32;

/// One built-in source: what feeds the live tile `tile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// The live tile it feeds (a LAN client can't push to it meanwhile).
    pub tile: TileId,
    #[serde(flatten)]
    pub kind: SourceKind,
    /// The key's title. Default: "CPU", "RAM", "GPU", "VRAM", "Disk"; for a clock, the time;
    /// for HTTP, none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Seconds between readings. Default: HTTP 60, CPU 2, memory 5, GPU 2,
    /// GPU memory 5, disk 60.
    /// A clock ticks every second and ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_secs: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SourceKind {
    /// GET `url`; the tile's value is the JSON at `value` (a JSON pointer such
    /// as `/data/count`), or the whole reply as text when `value` is unset.
    Http {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
        /// The line under the title; `{value}` is replaced. Default: the value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<String>,
        /// Draw a progress bar of value / max.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        /// More named values for the tile's look: name → JSON pointer, e.g.
        /// `{ users = "/stats/users" }`.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        fields: BTreeMap<String, String>,
    },
    /// Run a program (`argv[0]`, with the rest as its arguments; through
    /// `sh -c` / `cmd /C` only when `shell`); the value is its output: the
    /// JSON at `value`, or the first line (a number if it reads as one). Exit
    /// status other than 0 shows value `"error"` and the first stderr line.
    Command {
        argv: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        shell: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        /// Named values by JSON pointer, as for HTTP.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        fields: BTreeMap<String, String>,
        /// Kill it after this many seconds (default 10, at most 60).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_secs: Option<u32>,
    },
    /// Local time. `time` and `date` are strftime formats (default `%H:%M`
    /// and `%a %-d %b`); the value is the formatted time.
    Clock {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        date: Option<String>,
    },
    /// Total CPU use; the value is the percentage (0..=100).
    Cpu,
    /// Memory in use; the value is the percentage.
    Memory,
    /// How busy the GPU is (the busiest engine, as Task Manager shows it);
    /// the value is the percentage. With several, the one with the most
    /// video memory.
    Gpu,
    /// The GPU's video memory in use; the value is the percentage.
    GpuMemory,
    /// The disk holding `path` (default: the system drive / root); the value
    /// is the percentage **free**, the bar shows how full it is.
    Disk {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
}

impl SourceKind {
    /// A short name for lists: "http", "clock", "cpu", "memory", "gpu",
    /// "gpu_memory", "disk".
    pub fn name(&self) -> &'static str {
        match self {
            SourceKind::Http { .. } => "http",
            SourceKind::Command { .. } => "command",
            SourceKind::Clock { .. } => "clock",
            SourceKind::Cpu => "cpu",
            SourceKind::Memory => "memory",
            SourceKind::Gpu => "gpu",
            SourceKind::GpuMemory => "gpu_memory",
            SourceKind::Disk { .. } => "disk",
        }
    }

    /// The library look a tile fed by this source gets unless it picks one.
    pub fn default_look(&self) -> Option<&'static str> {
        match self {
            SourceKind::Cpu | SourceKind::Memory | SourceKind::Gpu | SourceKind::GpuMemory => {
                Some("meter")
            }
            SourceKind::Disk { .. } => Some("disk"),
            SourceKind::Clock { .. } => Some("clock"),
            SourceKind::Http { .. } | SourceKind::Command { .. } => None,
        }
    }

    /// How an HTTP or command source turns its output into a tile: the
    /// value's pointer, the line template, the bar's max, named values.
    pub fn extraction(&self) -> Option<Extraction<'_>> {
        match self {
            SourceKind::Http {
                value,
                line,
                max,
                fields,
                ..
            }
            | SourceKind::Command {
                value,
                line,
                max,
                fields,
                ..
            } => Some(Extraction {
                value: value.as_deref(),
                line: line.as_deref(),
                max: *max,
                fields,
            }),
            _ => None,
        }
    }
}

/// See [`SourceKind::extraction`].
pub struct Extraction<'a> {
    pub value: Option<&'a str>,
    pub line: Option<&'a str>,
    pub max: Option<f64>,
    pub fields: &'a BTreeMap<String, String>,
}

impl Source {
    /// Seconds between readings, defaults applied.
    pub fn interval_secs(&self) -> u32 {
        self.every_secs.unwrap_or(match self.kind {
            SourceKind::Http { .. } | SourceKind::Command { .. } => 60,
            SourceKind::Clock { .. } => 1,
            SourceKind::Cpu => 2,
            SourceKind::Memory => 5,
            SourceKind::Gpu => 2,
            SourceKind::GpuMemory => 5,
            SourceKind::Disk { .. } => 60,
        })
    }

    /// One line describing it, for lists: `cpu every 2s`, `http https://… /a/b`.
    pub fn summary(&self) -> String {
        let what = match &self.kind {
            SourceKind::Http { url, value, .. } => match value {
                Some(v) => format!("GET {url} → {v}"),
                None => format!("GET {url}"),
            },
            SourceKind::Disk { path: Some(p) } => format!("disk {p}"),
            SourceKind::Command { argv, shell, .. } => {
                let line = crate::cmdline::join_command_line(argv);
                let line = if line.chars().count() > 48 {
                    line.chars().take(47).collect::<String>() + "…"
                } else {
                    line
                };
                if *shell {
                    format!("run (shell) {line}")
                } else {
                    format!("run {line}")
                }
            }
            k => k.name().to_string(),
        };
        if matches!(self.kind, SourceKind::Clock { .. }) {
            what
        } else {
            format!("{what}, every {}s", self.interval_secs())
        }
    }

    /// Everything but the clock formats, which the daemon checks (it owns the
    /// time library).
    pub fn validate(&self) -> Result<(), Invalid> {
        let short = |what: &str, s: &str| {
            if s.chars().count() > MAX_SOURCE_TEXT {
                invalid(format!("{what} is over {MAX_SOURCE_TEXT} characters"))
            } else {
                Ok(())
            }
        };
        if let Some(t) = &self.title {
            short("title", t)?;
        }
        if let Some(e) = self.every_secs {
            let min = match self.kind {
                SourceKind::Http { .. } => MIN_HTTP_EVERY_SECS,
                SourceKind::Command { .. } => MIN_COMMAND_EVERY_SECS,
                _ => 1,
            };
            if !(min..=MAX_EVERY_SECS).contains(&e) {
                return invalid(format!(
                    "every_secs must be {min}..={MAX_EVERY_SECS} for {} sources",
                    self.kind.name()
                ));
            }
        }
        if let Some(x) = self.kind.extraction() {
            if x.fields.len() > crate::state::MAX_FIELDS {
                return invalid(format!("at most {} fields", crate::state::MAX_FIELDS));
            }
            for (k, p) in x.fields {
                crate::look::check_field_name(k)?;
                if !p.starts_with('/') || p.chars().count() > MAX_SOURCE_TEXT {
                    return invalid(format!(
                        "field {k}: {p:?} must be a JSON pointer starting with /"
                    ));
                }
            }
            if let Some(v) = x.value {
                if !v.is_empty() && !v.starts_with('/') {
                    return invalid(format!(
                        "value {v:?} must be a JSON pointer starting with / (e.g. /data/count)"
                    ));
                }
                short("value", v)?;
            }
            if let Some(l) = x.line {
                short("line", l)?;
            }
            if let Some(m) = x.max {
                if !(m.is_finite() && m > 0.0) {
                    return invalid("max must be a number above 0");
                }
            }
        }
        match &self.kind {
            SourceKind::Command {
                argv, timeout_secs, ..
            } => {
                if argv.is_empty() || argv[0].trim().is_empty() {
                    return invalid("a command source needs a program to run");
                }
                if argv.len() > MAX_COMMAND_ARGS {
                    return invalid(format!("at most {MAX_COMMAND_ARGS} words in a command"));
                }
                if argv.iter().any(|a| a.len() > 1024 || a.contains('\0')) {
                    return invalid("a command word is over 1024 characters or has a NUL");
                }
                if let Some(t) = timeout_secs {
                    if !(1..=MAX_COMMAND_TIMEOUT_SECS).contains(t) {
                        return invalid(format!(
                            "timeout_secs must be 1..={MAX_COMMAND_TIMEOUT_SECS}"
                        ));
                    }
                }
            }
            SourceKind::Http { url, headers, .. } => {
                let lower = url.to_ascii_lowercase();
                if !(lower.starts_with("http://") || lower.starts_with("https://"))
                    || url.len() < 10
                {
                    return invalid(format!(
                        "source url {url:?} must start with http:// or https://"
                    ));
                }
                if url.len() > 2048 {
                    return invalid("source url is over 2048 characters");
                }
                if headers.len() > MAX_SOURCE_HEADERS {
                    return invalid(format!("at most {MAX_SOURCE_HEADERS} headers"));
                }
                for (k, v) in headers {
                    if k.is_empty()
                        || !k
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    {
                        return invalid(format!("bad header name {k:?}"));
                    }
                    if v.contains(['\r', '\n']) {
                        return invalid(format!("header {k} has a line break"));
                    }
                }
            }
            SourceKind::Clock { time, date } => {
                for f in [time, date].into_iter().flatten() {
                    short("time format", f)?;
                }
            }
            SourceKind::Disk { path: Some(p) } => {
                if p.is_empty() || p.len() > 1024 {
                    return invalid("disk path must be 1..=1024 characters");
                }
            }
            SourceKind::Cpu
            | SourceKind::Memory
            | SourceKind::Gpu
            | SourceKind::GpuMemory
            | SourceKind::Disk { path: None } => {}
        }
        Ok(())
    }
}

/// Checks a whole list: each valid, at most [`MAX_SOURCES`], one per tile.
pub fn validate_sources(sources: &[Source]) -> Result<(), Invalid> {
    if sources.len() > MAX_SOURCES {
        return invalid(format!("at most {MAX_SOURCES} sources"));
    }
    for (i, s) in sources.iter().enumerate() {
        s.validate()
            .map_err(|e| Invalid(format!("source for {}: {e}", s.tile)))?;
        if sources[..i].iter().any(|o| o.tile == s.tile) {
            return invalid(format!("two sources feed {}", s.tile));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId::new(s).unwrap()
    }

    #[test]
    fn toml_reads_naturally() {
        #[derive(Deserialize, Serialize)]
        struct W {
            sources: Vec<Source>,
        }
        let w: W = toml::from_str(
            r#"
            [[sources]]
            tile = "web.count"
            type = "http"
            url = "https://example.com/stats.json"
            value = "/visitors"
            every_secs = 30
            max = 100
            headers = { Authorization = "Bearer x" }

            [[sources]]
            tile = "sys.cpu"
            type = "cpu"

            [[sources]]
            tile = "clock"
            type = "clock"
            time = "%H:%M:%S"
            "#,
        )
        .unwrap();
        assert_eq!(w.sources.len(), 3);
        assert!(matches!(&w.sources[0].kind, SourceKind::Http { max: Some(m), .. } if *m == 100.0));
        assert_eq!(w.sources[0].interval_secs(), 30);
        assert_eq!(w.sources[1].kind, SourceKind::Cpu);
        assert_eq!(w.sources[1].interval_secs(), 2);
        validate_sources(&w.sources).unwrap();
        // Round trip.
        let back: W = toml::from_str(&toml::to_string(&w).unwrap()).unwrap();
        assert_eq!(back.sources, w.sources);
    }

    #[test]
    fn a_command_source_reads_and_validates() {
        let s: Source = toml::from_str(
            r#"
            tile = "nas.temp"
            type = "command"
            argv = ["sensors", "-j"]
            value = "/coretemp/temp1"
            every_secs = 30
            "#,
        )
        .unwrap();
        s.validate().unwrap();
        assert_eq!(s.summary(), "run sensors -j, every 30s");
        assert_eq!(s.kind.extraction().unwrap().value, Some("/coretemp/temp1"));
        let with = |f: &dyn Fn(&mut Source)| {
            let mut c = s.clone();
            f(&mut c);
            c.validate()
        };
        let set_kind = |k: &mut Source, argv: Vec<String>, timeout: Option<u32>| {
            if let SourceKind::Command {
                argv: a,
                timeout_secs,
                ..
            } = &mut k.kind
            {
                *a = argv;
                *timeout_secs = timeout;
            }
        };
        assert!(with(&|c| set_kind(c, vec![], None)).is_err(), "no program");
        assert!(with(&|c| set_kind(c, vec!["x".into()], Some(0))).is_err());
        assert!(with(&|c| set_kind(c, vec!["x".into()], Some(61))).is_err());
        assert!(with(&|c| set_kind(c, vec!["x".into(); 33], None)).is_err());
        assert!(with(&|c| c.every_secs = Some(1)).is_err(), "at least 2 s");
    }

    #[test]
    fn validation_catches_mistakes() {
        let http = |url: &str, value: Option<&str>| Source {
            tile: tid("a"),
            kind: SourceKind::Http {
                url: url.into(),
                value: value.map(Into::into),
                headers: BTreeMap::new(),
                line: None,
                max: None,
                fields: BTreeMap::new(),
            },
            title: None,
            every_secs: None,
        };
        assert!(http("https://example.com/x", Some("/a/0"))
            .validate()
            .is_ok());
        assert!(http("ftp://example.com/x", None).validate().is_err());
        assert!(http("file:///etc/passwd", None).validate().is_err());
        assert!(http("https://example.com/x", Some("a.b"))
            .validate()
            .is_err());
        let mut fast = http("https://example.com/x", None);
        fast.every_secs = Some(1);
        assert!(fast.validate().is_err(), "HTTP polls at most every 5 s");
        let cpu = Source {
            tile: tid("a"),
            kind: SourceKind::Cpu,
            title: None,
            every_secs: Some(1),
        };
        assert!(cpu.validate().is_ok());
        assert!(
            validate_sources(&[cpu.clone(), cpu]).is_err(),
            "one source per tile"
        );
    }
}
