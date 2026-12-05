//! `rustdeck-herdr`: herdr plugin bridge. See `integrations/herdr/README.md`.

use std::fs::File;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use rustdeck_herdr::{offline, parse_agent_list, summarize};
use sd_cli::lan::{default_url, LanClient};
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
    },
    /// Run in the foreground.
    Run,
    /// Start in the background unless already running (herdr startup hook).
    Start,
    Stop,
    Status,
}

#[derive(Debug, Serialize, Deserialize)]
struct Config {
    url: String,
    token: String,
    tile: TileId,
    #[serde(default = "two")]
    interval_secs: u64,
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

fn setup(url: String, tile: TileId, token: Option<String>, key: Option<u8>) -> Result<(), String> {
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
                id: tile.clone(),
                icon: None,
                bg: None,
                stale_after_secs: None,
                rules: rustdeck_herdr::default_rules(),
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
        interval_secs: 2,
    };
    let text = toml::to_string(&cfg).map_err(|e| e.to_string())?;
    sd_config::atomic::write_atomic_private(&config_file(), text.as_bytes())
        .map_err(|e| e.to_string())?;
    println!("saved {}", config_file().display());
    Ok(())
}

fn herdr_agents() -> Result<Vec<rustdeck_herdr::Agent>, String> {
    let out = Command::new("herdr")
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
    loop {
        let state = match herdr_agents() {
            Ok(a) => summarize(&a),
            Err(e) => offline(&e),
        };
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
        } => setup(url, tile, token, key),
        Cmd::Run => run(),
        Cmd::Start => start(),
        Cmd::Stop => stop(),
        Cmd::Status => {
            let running = is_running();
            println!("{}", if running { "running" } else { "not running" });
            match load_config() {
                Ok(c) => println!("tile {} -> {}", c.tile, c.url),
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
