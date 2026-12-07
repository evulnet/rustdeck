//! Built-in sources: the daemon feeds live tiles itself, by polling a URL or
//! reading the clock, CPU, memory, GPU or a disk. They're configured through local
//! settings only; the LAN API can't add one, and can't push to a tile one feeds.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sd_proto::source::{Source, SourceKind};
use sd_proto::{Line, StateValue, TileId, TileState};

use crate::core::Daemon;

/// Largest HTTP reply read (bytes).
const MAX_REPLY: usize = 1 << 20;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest text a tile field takes (TileState's limit).
const MAX_TEXT: usize = 64;
/// Most of a command's stdout read (bytes).
const MAX_COMMAND_OUTPUT: usize = 64 * 1024;

/// Runs one task per configured source; restarts them all when
/// `sources_restart` fires (settings changed or restored).
pub async fn supervisor(d: Arc<Daemon>) {
    loop {
        let sources = d.core().settings.sources.clone();
        let tasks: Vec<_> = sources
            .into_iter()
            .map(|s| tokio::spawn(run(d.clone(), s)))
            .collect();
        d.sources_restart.notified().await;
        for t in tasks {
            t.abort();
        }
    }
}

async fn run(d: Arc<Daemon>, s: Source) {
    let every = Duration::from_secs(u64::from(s.interval_secs().max(1)));
    let label = format!("built-in {}", s.kind.name());
    match &s.kind {
        SourceKind::Http {
            url,
            value,
            headers,
            ..
        } => loop {
            let reply = fetch(&d.http, url, headers).await;
            push(&d, &s, http_state(&s, value.as_deref(), reply), &label);
            tokio::time::sleep(every).await;
        },
        SourceKind::Command {
            argv,
            shell,
            timeout_secs,
            ..
        } => {
            let timeout = Duration::from_secs(u64::from(
                timeout_secs.unwrap_or(sd_proto::source::DEFAULT_COMMAND_TIMEOUT_SECS),
            ));
            loop {
                let out = crate::actions::spawn_captured(
                    argv,
                    *shell,
                    None,
                    &Default::default(),
                    timeout,
                    MAX_COMMAND_OUTPUT,
                    true,
                )
                .await;
                push(&d, &s, command_state(&s, out), &label);
                tokio::time::sleep(every).await;
            }
        }
        SourceKind::Clock { time, date } => {
            let (time, date) = (
                time.clone().unwrap_or_else(|| DEFAULT_TIME.into()),
                date.clone().unwrap_or_else(|| DEFAULT_DATE.into()),
            );
            let mut last = None;
            loop {
                let st = clock_state(&s, &jiff::ZonedDateTime::now(), &time, &date);
                // Pushed when the text changes (once a minute with `%H:%M`).
                if last.as_ref() != Some(&st) {
                    push(&d, &s, st.clone(), &label);
                    last = Some(st);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        SourceKind::Gpu | SourceKind::GpuMemory => {
            let memory = matches!(s.kind, SourceKind::GpuMemory);
            let mut gpu = match tokio::task::spawn_blocking(sd_gpu::Gpu::open).await {
                Ok(Ok(g)) => g,
                Ok(Err(e)) => {
                    push(&d, &s, error_state(&s, &e), &label);
                    return;
                }
                Err(_) => return,
            };
            // Load is a rate: give the counters a moment past their baseline.
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut grace = Grace::default();
            loop {
                let r = tokio::task::spawn_blocking(move || {
                    let r = gpu.read();
                    (gpu, r)
                })
                .await;
                let Ok((g, reading)) = r else { return };
                gpu = g;
                let reading = gpu_reading(memory, reading);
                if grace.show(&s.tile, &reading) {
                    push(&d, &s, system_state(&s, reading), &label);
                }
                tokio::time::sleep(every).await;
            }
        }
        SourceKind::Cpu | SourceKind::Memory | SourceKind::Disk { .. } => {
            let mut sys = match sysinfo::System::new() {
                Ok(sys) => Some(sys),
                Err(e) => {
                    push(&d, &s, error_state(&s, &format!("can't read: {e}")), &label);
                    return;
                }
            };
            if matches!(s.kind, SourceKind::Cpu) {
                // The first CPU reading is a baseline; usage needs two.
                if let Some(sys) = sys.as_mut() {
                    sys.refresh_cpu_usage();
                }
                tokio::time::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL).await;
            }
            let mut grace = Grace::default();
            loop {
                let kind = s.kind.clone();
                let mut owned = sys.take().expect("system is put back each loop");
                // Off the async threads: reading disks can block (network mounts).
                let r = tokio::task::spawn_blocking(move || {
                    let st = read_system(&kind, &mut owned);
                    (owned, st)
                })
                .await;
                let Ok((owned, reading)) = r else { return };
                sys = Some(owned);
                if grace.show(&s.tile, &reading) {
                    push(&d, &s, system_state(&s, reading), &label);
                }
                tokio::time::sleep(every).await;
            }
        }
    }
}

/// Rides out one failed reading: the tile keeps its last good value unless
/// the next reading fails too (or there's never been a good one). Failures
/// go to the log, since a meter shows only "error".
#[derive(Debug, Default)]
struct Grace {
    failures: u32,
    had_good: bool,
}

impl Grace {
    /// Whether to show this reading on the tile.
    fn show(&mut self, tile: &TileId, r: &Reading) -> bool {
        let Reading::Failed(why) = r else {
            if self.failures > 0 {
                eprintln!("source {tile}: reading again");
            }
            self.failures = 0;
            self.had_good = true;
            return true;
        };
        self.failures += 1;
        if self.failures == 1 {
            eprintln!("source {tile}: {why}");
        }
        self.failures > 1 || !self.had_good
    }
}

fn push(d: &Daemon, s: &Source, state: TileState, label: &str) {
    if let Err(e) = d.core().push_live(s.tile.clone(), state, label) {
        eprintln!("source {}: {e}", s.tile);
        return;
    }
    d.refresh.notify_one();
}

/// What a fetch got: the HTTP status and body, or why there's none.
type Reply = Result<(u16, Vec<u8>), String>;

async fn fetch(
    http: &reqwest::Client,
    url: &str,
    headers: &std::collections::BTreeMap<String, String>,
) -> Reply {
    let mut req = http.get(url).timeout(HTTP_TIMEOUT);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let mut resp = req.send().await.map_err(|e| {
        if e.is_timeout() {
            "timed out".to_string()
        } else if e.is_connect() {
            "unreachable".to_string()
        } else {
            "request failed".to_string()
        }
    })?;
    let status = resp.status().as_u16();
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "reply cut off".to_string())?
    {
        if body.len() + chunk.len() > MAX_REPLY {
            return Err("reply over 1 MiB".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok((status, body))
}

/// The tile for an HTTP reply: the value (at `pointer`, or the whole body),
/// shown as the title unless the source has one, then it's the line.
pub fn http_state(s: &Source, pointer: Option<&str>, reply: Reply) -> TileState {
    let body = reply.and_then(|(status, body)| {
        if (200..300).contains(&status) {
            Ok(body)
        } else {
            Err(format!("HTTP {status}"))
        }
    });
    output_state(s, pointer, body)
}

/// What running a command got: exit status, stdout, stderr.
type Ran = Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String>;

/// The tile for a command's run: its stdout like an HTTP reply; a failed run
/// shows why (the exit code and the first line of stderr).
pub fn command_state(s: &Source, ran: Ran) -> TileState {
    let pointer = s.kind.extraction().and_then(|x| x.value);
    let body = ran.and_then(|(status, out, err)| {
        if status.success() {
            return Ok(out);
        }
        let err = String::from_utf8_lossy(&err);
        let first = err.lines().map(str::trim).find(|l| !l.is_empty());
        let code = match status.code() {
            Some(c) => format!("exit {c}"),
            None => "killed".to_string(),
        };
        Err(match first {
            Some(l) => format!("{code}: {l}"),
            None => code,
        })
    });
    output_state(s, pointer, body)
}

/// The tile for an output (an HTTP body, a command's stdout) or the reason
/// there's none.
fn output_state(s: &Source, pointer: Option<&str>, body: Result<Vec<u8>, String>) -> TileState {
    let mut fields = std::collections::BTreeMap::new();
    let x = s.kind.extraction();
    let value = body.and_then(|body| {
        // A field the output lacks is just missing (its text shows `–`).
        for (name, p) in x.iter().flat_map(|x| x.fields) {
            if let Ok(v) = extract(&body, Some(p)) {
                fields.insert(name.clone(), v);
            }
        }
        extract(&body, pointer)
    });
    let (line, max) = x.map(|x| (x.line, x.max)).unwrap_or_default();
    match value {
        Err(e) => error_state(s, &e),
        Ok(v) => {
            let text = match line {
                Some(l) => l.replace("{value}", &v.as_text()),
                None => v.as_text(),
            };
            let progress = max
                .zip(v.as_number())
                .map(|(m, n)| (n / m).clamp(0.0, 1.0) as f32);
            let mut st = shown(s.title.clone(), text, Some(v), progress);
            st.fields = fields;
            st
        }
    }
}

/// The value in a reply: the JSON at `pointer`, or the whole body.
pub fn extract(body: &[u8], pointer: Option<&str>) -> Result<StateValue, String> {
    match pointer.filter(|p| !p.is_empty()) {
        Some(p) => {
            let json: serde_json::Value =
                serde_json::from_slice(body).map_err(|_| "not JSON".to_string())?;
            let v = json.pointer(p).ok_or_else(|| format!("no {p} in it"))?;
            Ok(json_value(v))
        }
        None => {
            let text = String::from_utf8_lossy(body);
            let text = text.trim();
            Ok(match serde_json::from_str::<serde_json::Value>(text) {
                Ok(v @ (serde_json::Value::Number(_) | serde_json::Value::String(_))) => {
                    json_value(&v)
                }
                _ => {
                    // Not JSON: the first line, a number if it reads as one.
                    let first = text.lines().next().unwrap_or("").trim();
                    match first.parse::<f64>() {
                        Ok(n) if n.is_finite() => StateValue::Number(n),
                        _ => StateValue::Text(clip(first)),
                    }
                }
            })
        }
    }
}

fn json_value(v: &serde_json::Value) -> StateValue {
    match v {
        serde_json::Value::Number(n) => n
            .as_f64()
            .map(StateValue::Number)
            .unwrap_or_else(|| StateValue::Text(clip(&n.to_string()))),
        serde_json::Value::String(s) => StateValue::Text(clip(s)),
        other => StateValue::Text(clip(&other.to_string())),
    }
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_TEXT).collect()
}

/// A tile showing `text` big, or under `title` when there is one.
fn shown(
    title: Option<String>,
    text: String,
    value: Option<StateValue>,
    progress: Option<f32>,
) -> TileState {
    let text = clip(&text);
    let (title, lines) = match title {
        Some(t) => (Some(clip(&t)), vec![line(text)]),
        None => (Some(text), vec![]),
    };
    TileState {
        title,
        lines,
        value,
        progress,
        ..Default::default()
    }
}

fn line(text: String) -> Line {
    Line {
        text: clip(&text),
        color: None,
    }
}

/// A failed reading: value "error" (so a rule can colour it), and why.
fn error_state(s: &Source, why: &str) -> TileState {
    TileState {
        title: Some(clip(s.title.as_deref().unwrap_or("error"))),
        lines: vec![line(why.to_string())],
        value: Some(StateValue::Text("error".into())),
        ..Default::default()
    }
}

/// The library look a tile fed by `kind` gets unless it picks one.
pub const DEFAULT_TIME: &str = "%H:%M";
pub const DEFAULT_DATE: &str = "%a %-d %b";

/// Whether `format` is a usable strftime format (checked when settings are saved).
pub fn check_time_format(format: &str) -> Result<(), String> {
    jiff::fmt::strtime::format(format, &jiff::ZonedDateTime::now())
        .map(|_| ())
        .map_err(|e| format!("bad time format {format:?}: {e}"))
}

/// The clock tile: the time big and the date under it; with a title, both
/// go under that.
pub fn clock_state(s: &Source, now: &jiff::ZonedDateTime, time: &str, date: &str) -> TileState {
    let f = |fmt: &str| jiff::fmt::strtime::format(fmt, now).unwrap_or_else(|_| "?".into());
    let (t, dt) = (clip(&f(time)), clip(&f(date)));
    let mut lines = vec![];
    let title = match &s.title {
        Some(title) => {
            lines.push(line(t.clone()));
            clip(title)
        }
        None => t.clone(),
    };
    if !dt.is_empty() {
        lines.push(line(dt.clone()));
    }
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("time".to_string(), StateValue::Text(t.clone()));
    fields.insert("date".to_string(), StateValue::Text(dt.clone()));
    TileState {
        title: Some(title),
        lines,
        value: Some(StateValue::Text(t)),
        fields,
        ..Default::default()
    }
}

/// One CPU / memory / disk reading.
#[derive(Debug, Clone, PartialEq)]
pub enum Reading {
    Cpu { percent: f32 },
    Memory { used: u64, total: u64 },
    Disk { free: u64, total: u64 },
    Gpu { percent: f32, name: String },
    GpuMemory { used: u64, total: u64, name: String },
    Failed(String),
}

/// A GPU reading as a [`Reading`]: its load, or its memory.
pub fn gpu_reading(memory: bool, r: Result<sd_gpu::GpuReading, String>) -> Reading {
    match r {
        Err(e) => Reading::Failed(e),
        Ok(g) if memory => match (g.used, g.total) {
            (Some(used), Some(total)) => Reading::GpuMemory {
                used,
                total,
                name: g.name,
            },
            _ => Reading::Failed("this GPU doesn't report its memory".into()),
        },
        Ok(g) => match g.busy {
            Some(percent) => Reading::Gpu {
                percent,
                name: g.name,
            },
            None => Reading::Failed("this GPU doesn't report its load".into()),
        },
    }
}

fn read_system(kind: &SourceKind, sys: &mut sysinfo::System) -> Reading {
    match kind {
        SourceKind::Cpu => {
            sys.refresh_cpu_usage();
            Reading::Cpu {
                percent: sys.global_cpu_usage(),
            }
        }
        SourceKind::Memory => {
            sys.refresh_memory();
            Reading::Memory {
                used: sys.used_memory(),
                total: sys.total_memory(),
            }
        }
        SourceKind::Disk { path } => {
            let path = path
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_else(default_disk_path);
            let disks = match sysinfo::Disks::new_with_refreshed_list() {
                Ok(d) => d,
                Err(e) => return Reading::Failed(format!("can't list disks: {e}")),
            };
            let mounts: Vec<_> = disks
                .iter()
                .map(|d| {
                    (
                        d.mount_point().to_path_buf(),
                        d.available_space(),
                        d.total_space(),
                    )
                })
                .collect();
            match disk_for(&mounts, &path) {
                Some((free, total)) => Reading::Disk { free, total },
                None => Reading::Failed("no such disk".into()),
            }
        }
        _ => Reading::Failed("not a system source".into()),
    }
}

fn default_disk_path() -> PathBuf {
    if cfg!(windows) {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        PathBuf::from(format!("{drive}\\"))
    } else {
        PathBuf::from("/")
    }
}

/// The (free, total) of the mount holding `path`: the longest mount point
/// it's under. Windows paths compare case-insensitively.
pub fn disk_for(mounts: &[(PathBuf, u64, u64)], path: &Path) -> Option<(u64, u64)> {
    let norm = |p: &Path| -> PathBuf {
        if cfg!(windows) {
            let s = p.to_string_lossy().to_lowercase();
            PathBuf::from(drive_root(&s).unwrap_or(s))
        } else {
            p.to_path_buf()
        }
    };
    let path = norm(path);
    mounts
        .iter()
        .filter(|(m, _, total)| *total > 0 && path.starts_with(norm(m)))
        .max_by_key(|(m, _, _)| m.as_os_str().len())
        .map(|(_, free, total)| (*free, *total))
}

/// A bare Windows drive (`f:`, `F:/`) as its root, `f:\`. Windows reads `f:`
/// as "the current folder on F", which isn't under the mount point `F:\`.
pub fn drive_root(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let bare = match b.len() {
        2 => true,
        3 => b[2] == b'/' || b[2] == b'\\',
        _ => false,
    };
    (bare && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| format!("{}:\\", &s[..1]))
}

/// The tile for a CPU / memory / disk reading. The value is a whole
/// percentage: in use for CPU and memory, **free** for a disk.
pub fn system_state(s: &Source, r: Reading) -> TileState {
    let default_title = match s.kind {
        SourceKind::Cpu => "CPU",
        SourceKind::Memory => "RAM",
        SourceKind::Gpu => "GPU",
        SourceKind::GpuMemory => "VRAM",
        _ => "Disk",
    };
    let title = Some(clip(s.title.as_deref().unwrap_or(default_title)));
    let pct = |part: u64, total: u64| part as f64 * 100.0 / total.max(1) as f64;
    let num = |n: f64| StateValue::Number(n);
    // Sizes as numbers too, so a look can round them its own way
    // (`{used_gb:.1}`): decimal GB like the text, binary for video memory.
    let gb = |n: u64| num((n as f64 / 1e9 * 1000.0).round() / 1000.0);
    let gib_n = |n: u64| num((n as f64 / (1u64 << 30) as f64 * 1000.0).round() / 1000.0);
    let txt = |t: String| StateValue::Text(t);
    let (value, lines, progress, fields) = match r {
        Reading::Failed(why) => return error_state(s, &why),
        Reading::Cpu { percent } => {
            let p = f64::from(percent).clamp(0.0, 100.0).round();
            (
                p,
                vec![format!("{p}%")],
                p / 100.0,
                vec![("percent", num(p))],
            )
        }
        Reading::Memory { used, total } => {
            let p = pct(used, total).clamp(0.0, 100.0).round();
            let detail = format!("{} of {}", bytes(used), bytes(total));
            (
                p,
                vec![format!("{p}%"), detail.clone()],
                p / 100.0,
                vec![
                    ("percent", num(p)),
                    ("used", txt(bytes(used))),
                    ("total", txt(bytes(total))),
                    ("free", txt(bytes(total.saturating_sub(used)))),
                    ("detail", txt(detail)),
                    ("used_gb", gb(used)),
                    ("total_gb", gb(total)),
                    ("free_gb", gb(total.saturating_sub(used))),
                ],
            )
        }
        Reading::Gpu { percent, name } => {
            let p = f64::from(percent).clamp(0.0, 100.0).round();
            (
                p,
                vec![format!("{p}%")],
                p / 100.0,
                vec![("percent", num(p)), ("name", txt(clip(&name)))],
            )
        }
        Reading::GpuMemory { used, total, name } => {
            let p = pct(used, total).clamp(0.0, 100.0).round();
            // Video memory is sold in binary units: a "16 GB" card is 16 GiB.
            // The percentage is of what Windows can use; the size shown is
            // the card's.
            let size = card_size(total);
            let used_text = used_like(used, total);
            let detail = format!("{used_text} of {size}");
            (
                p,
                vec![format!("{p}%"), detail.clone()],
                p / 100.0,
                vec![
                    ("percent", num(p)),
                    ("used", txt(used_text)),
                    ("total", txt(size)),
                    ("free", txt(gib(total.saturating_sub(used)))),
                    ("detail", txt(detail)),
                    ("name", txt(clip(&name))),
                    ("used_gb", gib_n(used)),
                    ("total_gb", gib_n(total)),
                    ("free_gb", gib_n(total.saturating_sub(used))),
                ],
            )
        }
        Reading::Disk { free, total } => {
            let free_pct = pct(free, total).clamp(0.0, 100.0).round();
            let used_pct = (100.0 - pct(free, total)).clamp(0.0, 100.0);
            (
                free_pct,
                vec![format!("{} free", bytes(free)), format!("{free_pct}% free")],
                used_pct / 100.0,
                vec![
                    ("free", txt(bytes(free))),
                    ("total", txt(bytes(total))),
                    ("used", txt(bytes(total.saturating_sub(free)))),
                    ("free_percent", num(free_pct)),
                    ("used_percent", num(used_pct.round())),
                    ("percent", num(used_pct.round())),
                    (
                        "detail",
                        txt(format!("{} of {}", bytes(free), bytes(total))),
                    ),
                    ("free_gb", gb(free)),
                    ("total_gb", gb(total)),
                    ("used_gb", gb(total.saturating_sub(free))),
                ],
            )
        }
    };
    TileState {
        title,
        lines: lines.into_iter().map(line).collect(),
        value: Some(StateValue::Number(value)),
        progress: Some(progress as f32),
        fields: fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        ..Default::default()
    }
}

/// `11.9 GB`, `512 MB` in binary units (GiB written as GB, as Task Manager
/// and graphics cards' boxes do).
pub fn gib(n: u64) -> String {
    let n = n as f64;
    let (v, unit) = if n >= (1u64 << 30) as f64 {
        (n / (1u64 << 30) as f64, "GB")
    } else {
        (n / (1u64 << 20) as f64, "MB")
    };
    if v >= 100.0 {
        format!("{v:.0} {unit}")
    } else {
        format!("{v:.1} {unit}")
    }
}

/// A card's video memory as its box says: drivers and firmware keep a few
/// percent back, so a 16 GB card reports about 15.6 GiB. Within 5 % under a
/// whole GiB, that GiB (`16 GB`); otherwise as [`gib`] has it.
pub fn card_size(total: u64) -> String {
    let g = total as f64 / (1u64 << 30) as f64;
    let whole = g.ceil();
    if whole >= 1.0 && (whole - g) / whole <= 0.05 {
        format!("{whole:.0} GB")
    } else {
        gib(total)
    }
}

/// Video memory in use, as precise as [`card_size`] shows the card: whole GB
/// beside a whole-GB card (`16 GB of 16 GB`, not `15.6 GB of 16 GB`), MB
/// under 1 GB.
pub fn used_like(used: u64, total: u64) -> String {
    let g = used as f64 / (1u64 << 30) as f64;
    let size = card_size(total);
    if g >= 1.0 && size.ends_with(" GB") && !size.contains('.') {
        format!("{g:.0} GB")
    } else {
        gib(used)
    }
}

/// `9.8 GB`, `512 MB`, `1.2 TB` (decimal units, like disk labels).
pub fn bytes(n: u64) -> String {
    let n = n as f64;
    let (v, unit) = if n >= 1e12 {
        (n / 1e12, "TB")
    } else if n >= 1e9 {
        (n / 1e9, "GB")
    } else {
        (n / 1e6, "MB")
    };
    if v >= 100.0 {
        format!("{v:.0} {unit}")
    } else {
        format!("{v:.1} {unit}")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_failed_reading_keeps_the_last_value_and_two_show_the_error() {
        use super::{Grace, Reading};
        let tile = sd_proto::TileId::new("sys.gpu").unwrap();
        let good = Reading::Cpu { percent: 5.0 };
        let bad = Reading::Failed("PDH".into());
        let mut g = Grace::default();
        // Never read yet: an error shows straight away.
        assert!(g.show(&tile, &bad));
        assert!(g.show(&tile, &good));
        // One blip is skipped; a second in a row shows.
        assert!(!g.show(&tile, &bad));
        assert!(g.show(&tile, &good));
        assert!(!g.show(&tile, &bad));
        assert!(g.show(&tile, &bad));
        assert!(g.show(&tile, &bad));
        assert!(g.show(&tile, &good));
    }

    use super::*;
    use sd_proto::TileId;

    fn src(kind: SourceKind, title: Option<&str>) -> Source {
        Source {
            tile: TileId::new("t").unwrap(),
            kind,
            title: title.map(Into::into),
            every_secs: None,
        }
    }

    fn http(line: Option<&str>, max: Option<f64>) -> SourceKind {
        SourceKind::Http {
            url: "https://example.com/x".into(),
            value: None,
            headers: Default::default(),
            line: line.map(Into::into),
            max,
            fields: Default::default(),
        }
    }

    #[test]
    fn values_come_from_a_json_pointer_or_the_whole_body() {
        let body = br#"{"data": {"count": 42, "state": "ok", "list": [1, 2]}}"#;
        assert_eq!(
            extract(body, Some("/data/count")),
            Ok(StateValue::Number(42.0))
        );
        assert_eq!(
            extract(body, Some("/data/state")),
            Ok(StateValue::Text("ok".into()))
        );
        assert_eq!(
            extract(body, Some("/data/list/1")),
            Ok(StateValue::Number(2.0))
        );
        assert_eq!(extract(body, Some("/nope")), Err("no /nope in it".into()));
        assert_eq!(extract(b"<html>", Some("/a")), Err("not JSON".into()));
        assert_eq!(extract(b" 17.5\n", None), Ok(StateValue::Number(17.5)));
        assert_eq!(
            extract(b"\"degraded\"", None),
            Ok(StateValue::Text("degraded".into()))
        );
        assert_eq!(
            extract(b"all good\nmore", None),
            Ok(StateValue::Text("all good".into()))
        );
        let long = "x".repeat(200);
        assert_eq!(
            extract(long.as_bytes(), None).unwrap().as_text().len(),
            MAX_TEXT
        );
    }

    #[test]
    fn http_tiles_show_the_value_and_errors_say_why() {
        let ok = |s: &Source| http_state(s, Some("/n"), Ok((200, br#"{"n": 30}"#.to_vec())));
        let st = ok(&src(http(None, None), None));
        assert_eq!(st.title.as_deref(), Some("30"));
        assert!(st.lines.is_empty());
        let st = ok(&src(
            http(Some("{value} online"), Some(60.0)),
            Some("Users"),
        ));
        assert_eq!(st.title.as_deref(), Some("Users"));
        assert_eq!(st.lines[0].text, "30 online");
        assert_eq!(st.progress, Some(0.5));
        assert_eq!(st.value, Some(StateValue::Number(30.0)));
        st.validate().unwrap();

        let s = src(http(None, None), Some("Users"));
        let st = http_state(&s, None, Ok((503, vec![])));
        assert_eq!(st.value, Some(StateValue::Text("error".into())));
        assert_eq!(st.lines[0].text, "HTTP 503");
        let st = http_state(&s, None, Err("unreachable".into()));
        assert_eq!(st.lines[0].text, "unreachable");
        st.validate().unwrap();
    }

    #[test]
    fn clock_formats_local_time() {
        let now: jiff::ZonedDateTime = "2026-12-05T09:07:03[UTC]".parse().unwrap();
        let st = clock_state(
            &src(
                SourceKind::Clock {
                    time: None,
                    date: None,
                },
                None,
            ),
            &now,
            DEFAULT_TIME,
            DEFAULT_DATE,
        );
        assert_eq!(st.title.as_deref(), Some("09:07"));
        assert_eq!(st.lines[0].text, "Sat 5 Dec");
        assert_eq!(st.value, Some(StateValue::Text("09:07".into())));
        let st = clock_state(
            &src(
                SourceKind::Clock {
                    time: None,
                    date: None,
                },
                Some("UTC"),
            ),
            &now,
            "%H:%M:%S",
            "",
        );
        assert_eq!(st.title.as_deref(), Some("UTC"));
        assert_eq!(st.lines.len(), 1);
        assert_eq!(st.lines[0].text, "09:07:03");
        assert!(check_time_format("%H:%M").is_ok());
        assert!(check_time_format("%H:%").is_err());
    }

    #[test]
    fn gpu_readings_become_percentages() {
        let card = |busy, used, total| {
            Ok(sd_gpu::GpuReading {
                name: "Test GPU".into(),
                busy,
                used,
                total,
            })
        };
        let st = system_state(
            &src(SourceKind::Gpu, None),
            gpu_reading(false, card(Some(37.6), None, None)),
        );
        assert_eq!(st.title.as_deref(), Some("GPU"));
        assert_eq!(st.lines[0].text, "38%");
        assert_eq!(st.value, Some(StateValue::Number(38.0)));
        assert_eq!(
            st.fields.get("name"),
            Some(&StateValue::Text("Test GPU".into()))
        );
        let gib = 1u64 << 30;
        let st = system_state(
            &src(SourceKind::GpuMemory, None),
            gpu_reading(true, card(Some(5.0), Some(4 * gib), Some(16 * gib))),
        );
        assert_eq!(st.title.as_deref(), Some("VRAM"));
        assert_eq!(st.lines[1].text, "4 GB of 16 GB", "binary units, whole GB");
        // And as numbers, for a look's own rounding.
        assert_eq!(st.fields.get("used_gb"), Some(&StateValue::Number(4.0)));
        assert_eq!(st.fields.get("total_gb"), Some(&StateValue::Number(16.0)));
        assert_eq!(
            sd_proto::look::format_template("{used_gb:.0}/{total_gb:.0} GB", |n| st
                .fields
                .get(n)
                .cloned()),
            "4/16 GB"
        );
        // The size a card reports (RTX 5070 Ti: 15.6 GiB) shows as its box says.
        assert_eq!(card_size(16_771_973_120), "16 GB");
        assert_eq!(card_size(8 << 30), "8 GB");
        assert_eq!(card_size(7 << 30), "7 GB");
        // Used is as precise as the size: whole GB beside a whole card.
        assert_eq!(used_like(15_927 << 20, 16_771_973_120), "16 GB");
        assert_eq!(used_like(15_200 << 20, 16_771_973_120), "15 GB");
        assert_eq!(used_like(410 << 20, 16_771_973_120), "410 MB");
        assert_eq!(used_like(1200 << 20, 1536 << 20), "1.2 GB");
        // Not near a whole size (an integrated GPU's share): as it is.
        assert_eq!(card_size(1536 << 20), "1.5 GB");
        assert_eq!(card_size(512 << 20), "512 MB");
        assert_eq!(st.value, Some(StateValue::Number(25.0)));
        // What the card doesn't report, or a GPU that can't be read: an error.
        for (memory, r) in [
            (true, card(Some(5.0), None, Some(gib))),
            (false, card(None, Some(1), Some(gib))),
            (false, Err("no GPU found".to_string())),
        ] {
            let st = system_state(&src(SourceKind::Gpu, None), gpu_reading(memory, r));
            assert_eq!(st.value, Some(StateValue::Text("error".into())));
        }
    }

    #[test]
    fn system_readings_become_percentages() {
        let st = system_state(&src(SourceKind::Cpu, None), Reading::Cpu { percent: 23.4 });
        assert_eq!(st.title.as_deref(), Some("CPU"));
        assert_eq!(st.lines[0].text, "23%");
        assert_eq!(st.value, Some(StateValue::Number(23.0)));
        let st = system_state(
            &src(SourceKind::Memory, None),
            Reading::Memory {
                used: 9_800_000_000,
                total: 16_000_000_000,
            },
        );
        assert_eq!(st.lines[1].text, "9.8 GB of 16.0 GB");
        assert_eq!(st.fields.get("used_gb"), Some(&StateValue::Number(9.8)));
        assert_eq!(st.fields.get("free_gb"), Some(&StateValue::Number(6.2)));
        assert_eq!(st.value, Some(StateValue::Number(61.0)));
        let st = system_state(
            &src(SourceKind::Disk { path: None }, Some("NAS")),
            Reading::Disk {
                free: 1_200_000_000_000,
                total: 4_000_000_000_000,
            },
        );
        assert_eq!(st.title.as_deref(), Some("NAS"));
        assert_eq!(st.lines[0].text, "1.2 TB free");
        assert_eq!(
            st.value,
            Some(StateValue::Number(30.0)),
            "a disk's value is % free"
        );
        assert!(
            (st.progress.unwrap() - 0.7).abs() < 1e-6,
            "the bar shows how full"
        );
        st.validate().unwrap();
        let st = system_state(
            &src(SourceKind::Disk { path: None }, None),
            Reading::Failed("no such disk".into()),
        );
        assert_eq!(st.value, Some(StateValue::Text("error".into())));
    }

    #[test]
    fn a_bare_drive_letter_means_its_root() {
        use super::drive_root;
        assert_eq!(drive_root("f:").as_deref(), Some("f:\\"));
        assert_eq!(drive_root("F:/").as_deref(), Some("F:\\"));
        assert_eq!(drive_root("f:\\").as_deref(), Some("f:\\"));
        assert_eq!(drive_root("f:\\models"), None, "a folder stays as it is");
        assert_eq!(drive_root("/mnt"), None);
        assert_eq!(drive_root("1:"), None);
    }

    #[test]
    fn a_path_picks_the_deepest_mount_holding_it() {
        let mounts = vec![
            (PathBuf::from("/"), 10, 100),
            (PathBuf::from("/mnt/nas"), 20, 200),
            (PathBuf::from("/mnt/empty"), 0, 0),
        ];
        assert_eq!(
            disk_for(&mounts, Path::new("/mnt/nas/backups")),
            Some((20, 200))
        );
        assert_eq!(disk_for(&mounts, Path::new("/home")), Some((10, 100)));
        assert_eq!(
            disk_for(&mounts, Path::new("/mnt/nasty")),
            Some((10, 100)),
            "whole components only"
        );
        assert_eq!(disk_for(&mounts[1..], Path::new("/home")), None);
    }

    #[test]
    fn this_machine_reads_without_errors() {
        let mut sys = sysinfo::System::new().unwrap();
        assert!(
            matches!(read_system(&SourceKind::Memory, &mut sys), Reading::Memory { total, .. } if total > 0)
        );
        assert!(matches!(
            read_system(&SourceKind::Cpu, &mut sys),
            Reading::Cpu { .. }
        ));
        // The root disk, or C:\ on Windows.
        assert!(matches!(
            read_system(&SourceKind::Disk { path: None }, &mut sys),
            Reading::Disk { .. }
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_feeds_its_json_or_first_line_and_a_failure_says_why() {
        let src = |argv: &[&str], value: Option<&str>, timeout: Option<u32>| Source {
            tile: sd_proto::TileId::new("cmd").unwrap(),
            kind: SourceKind::Command {
                argv: argv.iter().map(|a| a.to_string()).collect(),
                shell: false,
                value: value.map(Into::into),
                line: Some("{value} °C".into()),
                max: Some(100.0),
                fields: [("load".to_string(), "/load".to_string())].into(),
                timeout_secs: timeout,
            },
            title: Some("CPU temp".into()),
            every_secs: None,
        };
        let run = |s: &Source| {
            let SourceKind::Command {
                argv, timeout_secs, ..
            } = &s.kind
            else {
                unreachable!()
            };
            let (argv, t) = (argv.clone(), timeout_secs.unwrap_or(10));
            async move {
                crate::actions::spawn_captured(
                    &argv,
                    false,
                    None,
                    &Default::default(),
                    Duration::from_secs(u64::from(t)),
                    MAX_COMMAND_OUTPUT,
                    true,
                )
                .await
            }
        };
        let json = src(
            &["echo", r#"{"temp": 41.5, "load": 0.7}"#],
            Some("/temp"),
            None,
        );
        let st = command_state(&json, run(&json).await);
        assert_eq!(st.value, Some(StateValue::Number(41.5)));
        assert_eq!(st.fields["load"], StateValue::Number(0.7));
        assert_eq!(st.lines[0].text, "41.5 °C");
        assert_eq!(st.progress, Some(0.415));

        let text = src(&["printf", "17\nsecond line\n"], None, None);
        let st = command_state(&text, run(&text).await);
        assert_eq!(st.value, Some(StateValue::Number(17.0)));

        let bad = src(&["sh", "-c", "echo oops >&2; exit 3"], None, None);
        let st = command_state(&bad, run(&bad).await);
        assert_eq!(st.value, Some(StateValue::Text("error".into())));
        assert_eq!(st.lines[0].text, "exit 3: oops");

        let slow = src(&["sleep", "5"], None, Some(1));
        let st = command_state(&slow, run(&slow).await);
        assert!(st.lines[0].text.contains("timed out"), "{:?}", st.lines);

        let missing = src(&["no-such-program-here"], None, None);
        let st = command_state(&missing, run(&missing).await);
        assert!(
            st.lines[0].text.contains("could not start"),
            "{:?}",
            st.lines
        );
    }
}
