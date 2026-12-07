//! `rustdeck-herdr`: herdr plugin bridge. See `integrations/herdr/README.md`.

use std::fs::File;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use rustdeck_herdr::{
    default_tile_for, machine_name, offline, parse_agent_list, summarize, titled, DoneAges,
};
use sd_client::{default_url, LanClient};
use sd_config::ipc::IpcClient;
use sd_config::Paths;
use sd_proto::ipc::{IpcRequest, IpcResponse};
use sd_proto::{Content, TileId, TileState};
use serde::{Deserialize, Serialize};

const DEFAULT_TILE: &str = "herdr.agents";
const KEEPALIVE: Duration = Duration::from_secs(60);

#[derive(Parser)]
#[command(
    name = "rustdeck-herdr",
    version,
    about = "Show herdr agent attention state on a rustdeck key"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// One-time setup: create a token scoped to `herdr.*` (via the local
    /// daemon) and save the bridge config. `--key N` also places the tile.
    Setup {
        #[arg(long, default_value_t = default_url())]
        url: String,
        #[arg(long, default_value = DEFAULT_TILE)]
        tile: TileId,
        /// Use this token instead of creating one (e.g. daemon on another machine).
        #[arg(long)]
        token: Option<String>,
        /// Put the live tile on this key of the active profile.
        #[arg(long)]
        key: Option<u8>,
        /// Title on the key (default: this machine's host name).
        #[arg(long)]
        name: Option<String>,
        /// Seconds before an unattended "done" (yellow) turns back to green; 0 = never.
        #[arg(long, default_value_t = ten_minutes())]
        done_fades_after: u64,
    },
    /// Interactive: ask for the rustdeck URL and a token made on the deck's
    /// machine, check them with a test push, save, and (re)start the bridge.
    /// What herdr's "Connect to rustdeck" action runs.
    Connect,
    /// Run in the foreground.
    Run,
    /// Start in the background unless already running (herdr startup hook).
    Start,
    Stop,
    /// Stop, then start (picks up a changed config).
    Restart,
    Status,
}

#[derive(Debug, Serialize, Deserialize)]
struct Config {
    url: String,
    token: String,
    tile: TileId,
    /// Shown as the key's title; default: this machine's host name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default = "two")]
    interval_secs: u64,
    /// A "done" (yellow) nobody looked at turns back to green after this
    /// many seconds; 0 = stay yellow until herdr clears it.
    #[serde(default = "ten_minutes")]
    done_fades_after_secs: u64,
}

fn ten_minutes() -> u64 {
    600
}

impl Config {
    fn name(&self) -> String {
        self.name.clone().unwrap_or_else(machine_name)
    }

    /// The state to push now.
    fn state(&self, ages: &mut DoneAges) -> TileState {
        let s = match herdr_agents() {
            Ok(mut a) => {
                let after = Duration::from_secs(self.done_fades_after_secs);
                if ages.fade(&mut a, std::time::SystemTime::now(), after) {
                    if let Err(e) = ages.save(&ages_file()) {
                        eprintln!("saving done ages: {e}");
                    }
                }
                summarize(&a)
            }
            Err(e) => offline(&e),
        };
        titled(s, &self.name())
    }
}

fn two() -> u64 {
    2
}

fn paths() -> Paths {
    Paths::from_env()
}

fn config_file() -> PathBuf {
    paths().config.join("herdr-bridge.toml")
}

/// When each "done" was first seen, kept across restarts (and reboots, so
/// not in the runtime dir).
fn ages_file() -> PathBuf {
    let dir = paths().data;
    let _ = std::fs::create_dir_all(&dir);
    dir.join("herdr-done-ages.json")
}

fn runtime_file(name: &str) -> PathBuf {
    paths().runtime.join(name)
}

fn load_config() -> Result<Config, String> {
    let f = config_file();
    let t = std::fs::read_to_string(&f)
        .map_err(|e| format!("{}: {e} (run `rustdeck-herdr setup` first)", f.display()))?;
    toml::from_str(&t).map_err(|e| format!("{}: {e}", f.display()))
}

fn ipc(req: IpcRequest) -> Result<IpcResponse, String> {
    let mut c = IpcClient::connect(&paths()).map_err(|e| format!("rustdeck daemon: {e}"))?;
    match c.request(&req).map_err(|e| e.to_string())? {
        IpcResponse::Error { message } => Err(message),
        r => Ok(r),
    }
}

fn setup(
    url: String,
    tile: TileId,
    token: Option<String>,
    key: Option<u8>,
    name: Option<String>,
    done_fades_after_secs: u64,
) -> Result<(), String> {
    let token = match token {
        Some(t) => t,
        None => match ipc(IpcRequest::CreateToken {
            label: "herdr".into(),
            scopes: vec!["herdr.*".into()],
        })? {
            IpcResponse::TokenCreated { token, .. } => token,
            r => return Err(format!("unexpected reply {r:?}")),
        },
    };
    if let Some(key) = key {
        let IpcResponse::Profile { mut profile } = ipc(IpcRequest::GetProfile { name: None })?
        else {
            return Err("unexpected reply".into());
        };
        profile.set_tile(sd_proto::Tile {
            key,
            content: Content::Live {
                look: None,
                id: tile.clone(),
                icon: None,
                bg: None,
                stale_after_secs: None,
                rules: rustdeck_herdr::default_rules(),
                tint: None,
            },
            label: None,
            action: None,
            press_feedback: None,
            cooldown_ms: None,
            long_press: None,
            toggle: None,
        });
        ipc(IpcRequest::PutProfile { profile })?;
        println!("placed live tile {tile} on key {key}");
    }
    let cfg = Config {
        url,
        token,
        tile,
        name,
        interval_secs: 2,
        done_fades_after_secs,
    };
    test_push(&cfg)?;
    save_config(&cfg)?;
    if is_running() {
        restart()?;
    }
    Ok(())
}

fn save_config(cfg: &Config) -> Result<(), String> {
    let text = toml::to_string(cfg).map_err(|e| e.to_string())?;
    sd_config::atomic::write_atomic_private(&config_file(), text.as_bytes())
        .map_err(|e| e.to_string())?;
    println!("saved {}", config_file().display());
    Ok(())
}

/// Push the current state once, so a wrong URL, token or firewall shows up
/// now rather than in a log later.
fn test_push(cfg: &Config) -> Result<(), String> {
    let client = LanClient::new(&cfg.url, Some(cfg.token.clone()))?;
    let state = cfg.state(&mut DoneAges::default());
    client.push(&cfg.tile, &state).map_err(|e| {
        format!(
            "test push to {} failed: {e}\n\
             Check: the deck machine's LAN API listens on a reachable address \
             (streamdeck-cli lan), its allow list and firewall let this machine in, \
             and the token's scope covers {}.",
            cfg.url, cfg.tile
        )
    })?;
    println!("test push ok: {} on {}", cfg.tile, cfg.url);
    Ok(())
}

fn prompt(q: &str, default: Option<&str>) -> Result<String, String> {
    use std::io::Write;
    match default {
        Some(d) => print!("{q} [{d}]: "),
        None => print!("{q}: "),
    }
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    if std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?
        == 0
    {
        return Err("no input".into());
    }
    let line = line.trim();
    Ok(match (line.is_empty(), default) {
        (true, Some(d)) => d.to_string(),
        _ => line.to_string(),
    })
}

fn connect() -> Result<(), String> {
    println!("Connect this herdr to a rustdeck daemon.");
    println!("On the deck's machine, make a token with:");
    println!("  streamdeck-cli token create --label herdr --scope 'herdr.*'");
    println!("(or GUI → Tokens). Its LAN API must listen on an address this machine can reach.");
    println!();
    let old = load_config().ok();
    loop {
        let url = prompt(
            "rustdeck URL (http://host:20520)",
            old.as_ref().map(|c| c.url.as_str()),
        )?;
        let token = match &old {
            Some(c) => {
                let t = prompt("Token (Enter keeps the saved one)", None)?;
                if t.is_empty() {
                    c.token.clone()
                } else {
                    t
                }
            }
            None => prompt("Token (sd1_…)", None)?,
        };
        let host = machine_name();
        let name = prompt(
            "Name on the key, to tell this herdr from others",
            Some(
                &old.as_ref()
                    .map(|c| c.name())
                    .unwrap_or_else(|| host.clone()),
            ),
        )?;
        let fresh_tile = default_tile_for(&host);
        let tile = prompt(
            "Tile id (each herdr on a deck needs its own)",
            Some(old.as_ref().map(|c| c.tile.as_str()).unwrap_or(&fresh_tile)),
        )?;
        let tile = match TileId::new(tile) {
            Ok(t) => t,
            Err(e) => {
                println!("{e}");
                continue;
            }
        };
        let cfg = Config {
            url,
            token,
            tile,
            // The host name is the default anyway: only save a chosen name.
            name: (name.trim() != host).then(|| name.trim().to_string()),
            interval_secs: 2,
            done_fades_after_secs: old
                .as_ref()
                .map(|c| c.done_fades_after_secs)
                .unwrap_or_else(ten_minutes),
        };
        match test_push(&cfg) {
            Ok(()) => {
                save_config(&cfg)?;
                restart()?;
                println!();
                println!(
                    "Done. On the deck: Live tiles → Incoming → {} → Put on key…",
                    cfg.tile
                );
                let _ = prompt("Press Enter to close", None);
                return Ok(());
            }
            Err(e) => {
                println!("{e}");
                if prompt("Try again? (y/n)", Some("y"))?.to_lowercase() != "y" {
                    return Err("not connected".into());
                }
            }
        }
    }
}

fn restart() -> Result<(), String> {
    stop()?;
    // The old bridge holds its lock until it has exited.
    let deadline = Instant::now() + Duration::from_secs(5);
    while is_running() {
        if Instant::now() > deadline {
            return Err("the old bridge didn't stop".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    start()
}

fn herdr_agents() -> Result<Vec<rustdeck_herdr::Agent>, String> {
    // Under herdr (startup hook, action, or a bridge they started) herdr says
    // where its binary is; otherwise it's on PATH.
    let herdr = std::env::var_os("HERDR_BIN_PATH").unwrap_or_else(|| "herdr".into());
    let out = Command::new(herdr)
        .args(["agent", "list"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("herdr: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("herdr: {}", err.lines().next().unwrap_or("failed")));
    }
    parse_agent_list(&String::from_utf8_lossy(&out.stdout))
}

fn run() -> Result<(), String> {
    let cfg = load_config()?;
    // Single instance: hold an exclusive lock for our lifetime.
    std::fs::create_dir_all(paths().runtime).map_err(|e| e.to_string())?;
    let lock = File::create(runtime_file("herdr-bridge.lock")).map_err(|e| e.to_string())?;
    if lock.try_lock().is_err() {
        return Err("another rustdeck-herdr is already running".into());
    }
    std::fs::write(
        runtime_file("herdr-bridge.pid"),
        std::process::id().to_string(),
    )
    .map_err(|e| e.to_string())?;
    let client = LanClient::new(&cfg.url, Some(cfg.token.clone()))?;
    eprintln!("rustdeck-herdr: {} -> {}", cfg.tile, cfg.url);
    let mut last: Option<(TileState, Instant)> = None;
    let mut ages = DoneAges::load(&ages_file());
    loop {
        let state = cfg.state(&mut ages);
        let due = match &last {
            Some((s, at)) => *s != state || at.elapsed() >= KEEPALIVE,
            None => true,
        };
        if due {
            match client.push(&cfg.tile, &state) {
                Ok(()) => last = Some((state, Instant::now())),
                Err(e) => {
                    eprintln!("push failed: {e}");
                    last = None;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(cfg.interval_secs.max(1)));
    }
}

fn is_running() -> bool {
    let Ok(f) = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime_file("herdr-bridge.lock"))
    else {
        return false;
    };
    match f.try_lock() {
        Ok(()) => {
            let _ = f.unlock();
            false
        }
        Err(_) => true,
    }
}

fn start() -> Result<(), String> {
    // Not set up yet is fine for a startup or event hook: nothing to do.
    if !config_file().exists() {
        println!(
            "not set up yet: run herdr's \"rustdeck: connect\" action, or rustdeck-herdr connect"
        );
        return Ok(());
    }
    load_config()?;
    if is_running() {
        println!("already running");
        return Ok(());
    }
    std::fs::create_dir_all(paths().runtime).map_err(|e| e.to_string())?;
    let log = File::create(runtime_file("herdr-bridge.log")).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.arg("run")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    println!(
        "started (pid {}), log {}",
        child.id(),
        runtime_file("herdr-bridge.log").display()
    );
    Ok(())
}

fn stop() -> Result<(), String> {
    if !is_running() {
        println!("not running");
        return Ok(());
    }
    let pid =
        std::fs::read_to_string(runtime_file("herdr-bridge.pid")).map_err(|e| e.to_string())?;
    let pid = pid.trim();
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return Err("bad pid file".into());
    }
    let ok = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/PID", pid, "/F"])
            .stdout(Stdio::null())
            .status()
    } else {
        Command::new("kill").arg(pid).status()
    }
    .map_err(|e| e.to_string())?
    .success();
    if !ok {
        return Err(format!("could not stop pid {pid}"));
    }
    println!("stopped");
    Ok(())
}

fn main() -> ExitCode {
    let r = match Cli::parse().cmd {
        Cmd::Setup {
            url,
            tile,
            token,
            key,
            name,
            done_fades_after,
        } => setup(url, tile, token, key, name, done_fades_after),
        Cmd::Connect => connect(),
        Cmd::Restart => restart(),
        Cmd::Run => run(),
        Cmd::Start => start(),
        Cmd::Stop => stop(),
        Cmd::Status => {
            let running = is_running();
            println!("{}", if running { "running" } else { "not running" });
            match load_config() {
                Ok(c) => println!("tile {} (\"{}\") -> {}", c.tile, c.name(), c.url),
                Err(e) => println!("{e}"),
            }
            Ok(())
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
