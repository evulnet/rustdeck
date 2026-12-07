use std::path::PathBuf;
use std::process::ExitCode;

use base64::Engine;
use clap::{Parser, Subcommand};
use sd_cli::lan::{default_url, LanClient, TOKEN_ENV};
use sd_cli::{direct, gif};
use sd_config::ipc::IpcClient;
use sd_config::Paths;
use sd_proto::ipc::{IpcRequest, IpcResponse};
use sd_proto::{Color, Fit, Label, Line, ProfileName, TileId, TileState};

#[derive(Parser)]
#[command(
    name = "streamdeck-cli",
    version,
    about = "rustdeck command-line client"
)]
struct Cli {
    /// Which deck to talk about, by name or hardware id (see `decks list`).
    /// Default: the first attached deck.
    #[arg(long, global = true, env = "RUSTDECK_DECK")]
    deck: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

/// `--deck`, applied to every daemon request this run.
static DECK: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

#[derive(Subcommand)]
enum Cmd {
    /// Paint an image (PNG/JPEG/GIF) on one key, directly on the device.
    /// For testing without the daemon; the daemon repaints its own tiles.
    Paint {
        image: PathBuf,
        #[arg(long, short)]
        key: u8,
        #[arg(long, default_value = "cover", value_parser = parse_fit)]
        fit: Fit,
        #[arg(long)]
        label: Option<String>,
        /// How long to play an animated GIF.
        #[arg(long, default_value_t = 10)]
        seconds: u64,
    },
    /// Set device brightness 0-100 (persisted when the daemon is running).
    Brightness { percent: u8 },
    /// Clear every key back to the device's idle screen (direct to device).
    Reset,
    /// Check animated GIFs against the key limits, and trim them.
    #[command(subcommand)]
    Gif(GifCmd),
    /// Daemon status (local).
    Status,
    /// LAN API status of a daemon, local or remote (no token needed).
    RemoteStatus {
        #[arg(long, default_value_t = default_url())]
        url: String,
    },
    /// Push live tile state to a daemon's LAN API (works from any machine).
    PushTile {
        id: TileId,
        #[arg(long, default_value_t = default_url())]
        url: String,
        /// Token (or set STREAMDECK_TOKEN).
        #[arg(long, env = TOKEN_ENV, hide_env_values = true)]
        token: Option<String>,
        #[arg(long)]
        title: Option<String>,
        /// A text line; repeat for more (max 4). Color with `#rrggbb:text`.
        #[arg(long = "line")]
        lines: Vec<String>,
        /// 0.0-1.0.
        #[arg(long)]
        progress: Option<f32>,
        #[arg(long, value_parser = parse_color)]
        bg: Option<Color>,
        #[arg(long, value_parser = parse_color)]
        fg: Option<Color>,
        /// Image file shown behind the text.
        #[arg(long)]
        image: Option<PathBuf>,
        /// The value the tile's rules match on (a number, or any text).
        #[arg(long)]
        value: Option<String>,
    },
    /// Manage LAN API tokens (local).
    #[command(subcommand)]
    Token(TokenCmd),
    /// Store an image in the daemon's asset store and print its id (local).
    #[command(subcommand)]
    Asset(AssetCmd),
    /// List, show and switch profiles (local).
    #[command(subcommand)]
    Profile(ProfileCmd),
    /// Back up settings, profiles, their images and token hashes to one zip.
    Backup {
        /// Output file (default: rustdeck-backup-<date>-<time>.zip here).
        file: Option<PathBuf>,
        /// Leave the LAN API tokens out (they'd need re-creating after a restore).
        #[arg(long)]
        no_tokens: bool,
    },
    /// Replace the current config with a backup. A safety backup of the
    /// current state is saved first.
    Restore {
        file: PathBuf,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
        /// Agree to the backup's command sources (programs the daemon will
        /// run every few seconds); needed with --yes when it has any.
        #[arg(long)]
        allow_commands: bool,
    },
    /// Start rustdeck at login, for this user only. Windows: the tray app
    /// (Run key). Linux: a systemd user unit. macOS: a LaunchAgent.
    #[command(subcommand)]
    Autostart(AutostartCmd),
    /// List, name and forget decks. Each deck keeps its own profile.
    #[command(subcommand)]
    Decks(DecksCmd),
    /// Every live tile id the daemon has been sent or shows: when it was
    /// last pushed, by which token, and which keys show it (local).
    Live,
    /// Built-in data sources: the daemon itself feeds a live tile from a URL,
    /// the clock, or this machine's CPU, memory or a disk (local).
    #[command(subcommand)]
    Source(SourceCmd),
    /// Switch profiles by the app that has the focus (local; Windows, and
    /// Linux on X11). With no subcommand, lists the rules and recent apps.
    Focus {
        #[command(subcommand)]
        cmd: Option<FocusCmd>,
    },
    /// Show or change idle dimming and sleep (local). With no options, shows them.
    Idle {
        /// Dim decks after this many seconds without a key press.
        #[arg(long, conflicts_with = "off")]
        after: Option<u32>,
        /// Brightness while dimmed, percent.
        #[arg(long)]
        to: Option<u8>,
        /// Never dim.
        #[arg(long)]
        off: bool,
        /// Put decks to sleep (screen off, animations paused) after this many
        /// seconds without a key press; no sooner than they dim. Default 7200 (2 h).
        #[arg(long, conflicts_with = "never_sleep")]
        sleep_after: Option<u32>,
        /// Never sleep.
        #[arg(long)]
        never_sleep: bool,
    },
    /// Show or change the LAN API listener (local). With no options, shows it.
    Lan {
        /// `ip:port` to listen on, e.g. 0.0.0.0:20520 or this machine's LAN IP.
        /// Anything but loopback makes the API reachable from the network.
        #[arg(long)]
        listen: Option<String>,
        /// Only these addresses / CIDR ranges may call the API, e.g.
        /// `--allow 192.0.2.45 --allow 192.0.2.0/24`. Loopback always may.
        #[arg(long)]
        allow: Vec<String>,
        /// Remove the allow list: anyone who can reach the listener may call it.
        #[arg(long, conflicts_with = "allow")]
        allow_any: bool,
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
        #[arg(long)]
        disable: bool,
        /// Serve HTTPS (`on`) or plain HTTP (`off`). With HTTPS, other
        /// machines must use it; this machine may still use plain HTTP.
        #[arg(long, value_parser = ["on", "off"])]
        tls: Option<String>,
        /// Use your own certificate chain and key (PEM files) for HTTPS,
        /// instead of the self-signed one.
        #[arg(long, requires = "tls_key")]
        tls_cert: Option<PathBuf>,
        #[arg(long, requires = "tls_cert")]
        tls_key: Option<PathBuf>,
        /// Go back to the self-signed certificate.
        #[arg(long, conflicts_with_all = ["tls_cert", "tls_key"])]
        tls_self_signed: bool,
    },
}

#[derive(Subcommand)]
enum FocusCmd {
    /// The rules, the fallback, and the apps focused lately.
    List,
    /// While APP has the focus, show PROFILE (on every deck, or only the
    /// one `--deck` names). APP is the program's name without `.exe`, as
    /// `focus list` shows it. Replaces a rule for the same app and deck.
    Add { app: String, profile: String },
    /// Drop APP's rule (for `--deck`'s deck, or the every-deck one).
    Remove { app: String },
    /// When an app no rule names gets the focus, show PROFILE; `--none`:
    /// stay on whatever is showing.
    Fallback {
        #[arg(required_unless_present = "none")]
        profile: Option<String>,
        #[arg(long, conflicts_with = "profile")]
        none: bool,
    },
}

#[derive(Subcommand)]
// Parsed once per run; boxing the big variant buys nothing.
#[allow(clippy::large_enum_variant)]
enum SourceCmd {
    /// Every source, and the tile it feeds.
    List,
    /// Feed live tile TILE (replacing its source, if it has one). Then put
    /// TILE on a key, e.g. GUI → Settings → Sources → Put on a key.
    #[command(group(clap::ArgGroup::new("kind").required(true).multiple(false)))]
    Add {
        tile: String,
        /// GET this URL every `--every` seconds (default 60, at least 5).
        #[arg(long, group = "kind")]
        http: Option<String>,
        /// Local time and date.
        #[arg(long, group = "kind")]
        clock: bool,
        /// CPU use, %.
        #[arg(long, group = "kind")]
        cpu: bool,
        /// Memory in use, %.
        #[arg(long, group = "kind")]
        memory: bool,
        /// GPU use, % (the busiest engine, as Task Manager shows it).
        #[arg(long, group = "kind")]
        gpu: bool,
        /// GPU video memory in use, %.
        #[arg(long, group = "kind")]
        gpu_memory: bool,
        /// Free space (value: % free) on the disk holding PATH (default: the
        /// system drive, or /).
        #[arg(long, group = "kind", value_name = "PATH", num_args = 0..=1, default_missing_value = "")]
        disk: Option<String>,
        /// Run this command line every `--every` seconds (default 60, at least
        /// 2), e.g. `--command "sensors -j"`; its output is the value. Double
        /// quotes group words. Runs the program directly, no shell, unless
        /// `--shell`.
        #[arg(long, group = "kind", value_name = "COMMAND LINE")]
        command: Option<String>,
        /// Command: run it through `sh -c` (Windows: `cmd /C`), for pipes and
        /// the like.
        #[arg(long)]
        shell: bool,
        /// Command: kill it after this many seconds (default 10, at most 60).
        #[arg(long)]
        timeout: Option<u32>,
        /// HTTP or command: the JSON pointer to the value, e.g. /data/count.
        /// Default: the whole output (its first line, unless it's JSON).
        #[arg(long)]
        value: Option<String>,
        /// HTTP: a request header, `Name: value` (repeatable).
        #[arg(long = "header")]
        headers: Vec<String>,
        /// HTTP or command: the line under the title; `{value}` is replaced.
        #[arg(long)]
        line: Option<String>,
        /// HTTP or command: draw a progress bar of value / MAX.
        #[arg(long)]
        max: Option<f64>,
        /// HTTP or command: another named value for the tile's look,
        /// `name=/json/pointer` (repeatable), e.g. `--field users=/stats/users`.
        #[arg(long = "field")]
        fields: Vec<String>,
        /// Clock: strftime format for the time (default %H:%M).
        #[arg(long)]
        time: Option<String>,
        /// Clock: strftime format for the date (default "%a %-d %b"; "" for none).
        #[arg(long)]
        date: Option<String>,
        /// The key's title (default: CPU / RAM / Disk; the time; none for HTTP).
        #[arg(long)]
        title: Option<String>,
        /// Seconds between readings.
        #[arg(long)]
        every: Option<u32>,
    },
    /// Stop feeding TILE.
    Remove { tile: String },
}

#[derive(Subcommand)]
enum DecksCmd {
    /// Every deck the daemon knows, attached or not.
    List,
    /// Name a deck (or, with no name, clear it). Names work wherever a deck id does.
    Rename { deck: String, name: Option<String> },
    /// Forget an unplugged deck: which profile it showed, and its name.
    /// `--unplugged` forgets every deck that isn't attached (handy for one
    /// with an id you can't type).
    #[command(group(clap::ArgGroup::new("which").required(true)))]
    Forget {
        #[arg(group = "which")]
        deck: Option<String>,
        #[arg(long, group = "which")]
        unplugged: bool,
    },
}

#[derive(Subcommand)]
enum AutostartCmd {
    /// Install the login entry. It runs the program next to this one, and keeps
    /// `RUSTDECK_HOME` if set.
    Enable,
    /// Remove the login entry.
    Disable,
    /// Whether the login entry is installed.
    Status,
}

#[derive(Subcommand)]
enum TokenCmd {
    /// Create a token. The secret is printed once; only its hash is kept.
    Create {
        #[arg(long)]
        label: String,
        /// Tile-id pattern this token may update: `nas.disk`, `nas.*` or `*`. Repeatable.
        #[arg(long = "scope", required = true)]
        scopes: Vec<String>,
    },
    List,
    Revoke {
        label: String,
    },
}

#[derive(Subcommand)]
enum AssetCmd {
    /// Add an image. A GIF over 300 frames / 4 MB is refused; pass --trim to
    /// store the suggested loop instead.
    Add {
        #[arg(required_unless_present = "icon")]
        file: Option<PathBuf>,
        /// Add a built-in icon instead of a file (see `asset icons`).
        #[arg(long, conflicts_with = "file")]
        icon: Option<String>,
        #[arg(long)]
        trim: bool,
    },
    /// List the built-in icons: simple shapes on a transparent background,
    /// which a live rule's tint fills with its colour.
    Icons,
}

#[derive(Subcommand)]
enum ProfileCmd {
    List,
    /// Print a profile as TOML (default: the active one).
    Show {
        name: Option<ProfileName>,
    },
    Switch {
        name: ProfileName,
    },
    /// Delete a profile (not one a deck is showing).
    Delete {
        name: ProfileName,
    },
    /// Write one profile and the images it uses to a zip, to share it or move
    /// it to another machine.
    Export {
        name: ProfileName,
        file: PathBuf,
    },
    /// Add the profile from an export. A name already taken gets -2, -3…
    Import {
        file: PathBuf,
        /// Save it under this name instead.
        #[arg(long = "as")]
        name: Option<ProfileName>,
        /// Overwrite a profile with the same name.
        #[arg(long)]
        replace: bool,
    },
    /// Move key FROM's tile to key TO; what was on TO goes to FROM.
    MoveKey {
        from: u8,
        to: u8,
        /// The profile (default: the one the deck shows).
        #[arg(long)]
        profile: Option<ProfileName>,
    },
}

#[derive(Subcommand)]
enum GifCmd {
    /// Show frames/size and, if over the limit, the suggested loop.
    Check { file: PathBuf },
    /// Write a trimmed copy (the suggested loop unless --start/--end are given).
    Trim {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, requires = "end")]
        start: Option<usize>,
        #[arg(long, requires = "start")]
        end: Option<usize>,
    },
}

fn parse_fit(s: &str) -> Result<Fit, String> {
    Fit::ALL
        .into_iter()
        .find(|f| f.to_string() == s)
        .ok_or_else(|| "fit must be cover, contain or stretch".into())
}

fn parse_color(s: &str) -> Result<Color, String> {
    Color::parse(s).ok_or_else(|| "want #rrggbb".into())
}

fn parse_line(s: &str) -> Line {
    match s.split_once(':') {
        Some((c, text)) if c.starts_with('#') => match Color::parse(c) {
            Some(color) => Line {
                text: text.to_string(),
                color: Some(color),
            },
            None => Line {
                text: s.to_string(),
                color: None,
            },
        },
        _ => Line {
            text: s.to_string(),
            color: None,
        },
    }
}

/// Like [`ipc`] but a missing daemon is an error.
fn daemon(req: IpcRequest) -> Result<IpcResponse, String> {
    ipc(req)?.ok_or_else(|| "the daemon (streamdeckd) is not running".to_string())
}

fn read(p: &PathBuf) -> Result<Vec<u8>, String> {
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// The daemon resolves paths itself, so send it absolute ones.
fn absolute(p: &std::path::Path) -> Result<PathBuf, String> {
    std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn print_backup(info: &sd_proto::ipc::BackupInfo) {
    let names: Vec<&str> = info.profiles.iter().map(|p| p.as_str()).collect();
    println!(
        "  rustdeck {}, {} profile(s) [{}], {} image(s), tokens: {}",
        info.version,
        names.len(),
        names.join(", "),
        info.assets,
        if info.tokens { "yes" } else { "no" }
    );
    if info.missing_assets > 0 {
        println!(
            "  {} image(s) were already missing when it was made",
            info.missing_assets
        );
    }
    if let (Some(listen), Some(enabled)) = (&info.lan_listen, info.lan_enabled) {
        println!(
            "  LAN API: {} on {listen}",
            if enabled { "enabled" } else { "disabled" }
        );
    }
    if !info.commands.is_empty() {
        println!("  commands it runs every few seconds (command sources):");
        for c in &info.commands {
            println!("    {c}");
        }
    }
}

fn ipc(req: IpcRequest) -> Result<Option<IpcResponse>, String> {
    let Ok(mut c) = IpcClient::connect(&Paths::from_env()) else {
        return Ok(None);
    };
    let req = match DECK.get().cloned().flatten() {
        Some(deck) => IpcRequest::ForDeck {
            deck,
            request: Box::new(req),
        },
        None => req,
    };
    match c.request(&req).map_err(|e| format!("daemon: {e}"))? {
        IpcResponse::Error { message } => Err(message),
        r => Ok(Some(r)),
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let _ = DECK.set(cli.deck.clone());
    match cli.cmd {
        Cmd::Decks(c) => decks(c)?,
        Cmd::Live => match daemon(IpcRequest::ListLive)? {
            IpcResponse::Live { tiles } if tiles.is_empty() => {
                println!("nothing pushed yet, and no key shows a live tile")
            }
            IpcResponse::Live { tiles } => print_live(&tiles),
            r => return Err(format!("unexpected reply {r:?}")),
        },
        Cmd::Source(cmd) => source_cmd(cmd)?,
        Cmd::Focus { cmd } => focus_cmd(cmd.unwrap_or(FocusCmd::List))?,
        Cmd::Idle {
            after,
            to,
            off,
            sleep_after,
            never_sleep,
        } => {
            let mut s = match daemon(IpcRequest::GetSettings)? {
                IpcResponse::Settings { settings } => settings,
                r => return Err(format!("unexpected reply {r:?}")),
            };
            if after.is_some() || to.is_some() || off || sleep_after.is_some() || never_sleep {
                if after.is_some() || off {
                    s.idle.dim_after_secs = after;
                }
                if let Some(t) = to {
                    s.idle.dim_to = t;
                }
                if let Some(a) = sleep_after {
                    s.idle.sleep_after_secs = a.max(1);
                }
                if never_sleep {
                    s.idle.sleep_after_secs = 0;
                }
                s.idle.validate()?;
                daemon(IpcRequest::PutSettings {
                    settings: s.clone(),
                })?;
            }
            match s.idle.dim_after_secs {
                Some(a) => println!(
                    "idle: dim to {}% after {a} s without a key press",
                    s.idle.dim_to
                ),
                None => println!("idle: never dims"),
            }
            match s.idle.sleeps() {
                Some(a) => println!("idle: sleeps after {a} s without a key press"),
                None => println!("idle: never sleeps"),
            }
        }
        Cmd::Lan {
            listen,
            allow,
            allow_any,
            enable,
            disable,
            tls,
            tls_cert,
            tls_key,
            tls_self_signed,
        } => {
            let mut s = match daemon(IpcRequest::GetSettings)? {
                IpcResponse::Settings { settings } => settings,
                r => return Err(format!("unexpected reply {r:?}")),
            };
            let change = listen.is_some()
                || !allow.is_empty()
                || allow_any
                || enable
                || disable
                || tls.is_some()
                || tls_cert.is_some()
                || tls_self_signed;
            if let Some(t) = &tls {
                s.lan.tls = t == "on";
            }
            if let (Some(c), Some(k)) = (tls_cert, tls_key) {
                s.lan.tls_cert = Some(absolute(&c)?);
                s.lan.tls_key = Some(absolute(&k)?);
            }
            if tls_self_signed {
                s.lan.tls_cert = None;
                s.lan.tls_key = None;
            }
            if let Some(l) = listen {
                s.lan.listen = l;
            }
            if !allow.is_empty() {
                s.lan.allow = allow;
            }
            if allow_any {
                s.lan.allow.clear();
            }
            if enable || disable {
                s.lan.enabled = enable;
            }
            if change {
                daemon(IpcRequest::PutSettings {
                    settings: s.clone(),
                })?;
            }
            println!(
                "LAN API {} on {}{}",
                if s.lan.enabled { "on" } else { "off" },
                s.lan.listen,
                if s.lan.tls { " (HTTPS)" } else { "" }
            );
            if s.lan.tls {
                match &s.lan.tls_cert {
                    Some(c) => println!("certificate: {}", c.display()),
                    None => {
                        // The pin, once the listener is up with the new settings.
                        std::thread::sleep(std::time::Duration::from_millis(if change {
                            500
                        } else {
                            0
                        }));
                        if let Ok(IpcResponse::Status { status }) = daemon(IpcRequest::Status) {
                            if let Some(p) = status.lan_tls_pin {
                                println!("self-signed certificate, pin: {p}");
                                println!("  e.g. curl -k --pinnedpubkey '{p}' https://…");
                            }
                        }
                    }
                }
            }
            if s.lan.allow.is_empty() {
                println!("allowed from: anywhere that can reach it (token still required)");
            } else {
                println!("allowed from: {} (and loopback)", s.lan.allow.join(", "));
            }
        }
        Cmd::Paint {
            image,
            key,
            fit,
            label,
            seconds,
        } => {
            let bytes = read(&image)?;
            let mut deck = direct::open()?;
            let frames = direct::prepare(deck.kind(), &bytes, fit, label.map(Label::new))?;
            if frames.len() > 1 {
                println!("playing {} frames for {seconds}s", frames.len());
            }
            direct::paint(&mut deck, key, &frames, seconds)?;
            println!("painted key {key}");
        }
        Cmd::Brightness { percent } => {
            if percent > 100 {
                return Err("brightness must be 0-100".into());
            }
            if ipc(IpcRequest::SetBrightness { percent })?.is_some() {
                println!("brightness {percent}% (saved in the active profile)");
            } else {
                direct::open()?
                    .set_brightness(percent)
                    .map_err(|e| e.to_string())?;
                println!("brightness {percent}% (no daemon running: not saved)");
            }
        }
        Cmd::Reset => {
            direct::open()?.reset().map_err(|e| e.to_string())?;
            println!("deck reset");
        }
        Cmd::Gif(GifCmd::Check { file }) => {
            let (info, sugg) = gif::check(&read(&file)?)?;
            println!("{}", gif::describe(&info));
            match (info.limit_problem(), sugg) {
                (Some(problem), Some(s)) => {
                    println!("{problem}");
                    println!(
                        "suggested loop: frames {}..{} ({} frames, seam similarity {:.0}%)",
                        s.start,
                        s.end,
                        s.len(),
                        s.similarity * 100.0
                    );
                    println!(
                        "trim it with: streamdeck-cli gif trim {} out.gif",
                        file.display()
                    );
                }
                _ => println!("within limits"),
            }
        }
        Cmd::Gif(GifCmd::Trim {
            input,
            output,
            start,
            end,
        }) => {
            let (out, s, e) = gif::trim_to(&read(&input)?, start.zip(end))?;
            std::fs::write(&output, &out).map_err(|e| format!("{}: {e}", output.display()))?;
            let info = sd_render::gif::analyze(&out).map_err(|e| e.to_string())?;
            println!(
                "wrote {} (frames {s}..{e}): {}",
                output.display(),
                gif::describe(&info)
            );
        }
        Cmd::Autostart(c) => autostart(c)?,
        Cmd::Backup { file, no_tokens } => {
            let file = match file {
                Some(f) => f,
                None => PathBuf::from(sd_config::backup::default_file_name(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                )),
            };
            let path = absolute(&file)?;
            match daemon(IpcRequest::Backup {
                path,
                include_tokens: !no_tokens,
            })? {
                IpcResponse::BackupInfo { info } => {
                    println!("wrote {}", info.path.display());
                    print_backup(&info);
                }
                r => return Err(format!("unexpected reply: {r:?}")),
            }
        }
        Cmd::Restore {
            file,
            yes,
            allow_commands,
        } => {
            let path = absolute(&file)?;
            let info = match daemon(IpcRequest::InspectBackup { path: path.clone() })? {
                IpcResponse::BackupInfo { info } => info,
                r => return Err(format!("unexpected reply: {r:?}")),
            };
            print_backup(&info);
            let has_commands = !info.commands.is_empty();
            if yes && has_commands && !allow_commands {
                return Err(
                    "this backup has command sources (above); add --allow-commands to restore it"
                        .into(),
                );
            }
            if !yes {
                eprint!(
                    "Replace the current settings and profiles with this backup{}? [y/N] ",
                    if has_commands {
                        ", and run the commands above"
                    } else {
                        ""
                    }
                );
                let mut line = String::new();
                std::io::stdin()
                    .read_line(&mut line)
                    .map_err(|e| e.to_string())?;
                if !matches!(line.trim(), "y" | "Y" | "yes") {
                    return Err("not restored".into());
                }
            }
            // Agreed: with --allow-commands, or by answering y after the list.
            match daemon(IpcRequest::Restore {
                path,
                allow_commands: has_commands,
            })? {
                IpcResponse::Restored { safety_backup, .. } => {
                    println!(
                        "restored; the previous state is in {}",
                        safety_backup.display()
                    );
                }
                r => return Err(format!("unexpected reply: {r:?}")),
            }
        }
        Cmd::Status => match daemon(IpcRequest::Status)? {
            IpcResponse::Status { status: s } => {
                println!(
                    "streamdeckd {} up {}s, profile {:?}",
                    s.version,
                    s.uptime_secs,
                    s.active_profile.as_str()
                );
                match s.device {
                    Some(d) => println!(
                        "device: {} ({} keys, firmware {})",
                        d.model,
                        d.key_count,
                        d.firmware.unwrap_or_else(|| "?".into())
                    ),
                    None => println!("device: not connected"),
                }
                if s.decks.len() > 1 {
                    println!("decks:");
                    print_decks(&s.decks, s.deck.as_deref());
                }
                println!("lan api: {}", s.lan_listen.unwrap_or_else(|| "off".into()));
            }
            r => return Err(format!("unexpected reply {r:?}")),
        },
        Cmd::RemoteStatus { url } => {
            let s = LanClient::new(&url, None)?.status()?;
            println!(
                "streamdeckd {} up {}s; device {} ({} keys)",
                s.version,
                s.uptime_secs,
                if s.device_connected {
                    "connected"
                } else {
                    "not connected"
                },
                s.key_count
            );
        }
        Cmd::PushTile {
            id,
            url,
            token,
            title,
            lines,
            progress,
            bg,
            fg,
            image,
            value,
        } => {
            let image = match image {
                Some(p) => Some(base64::engine::general_purpose::STANDARD.encode(read(&p)?)),
                None => None,
            };
            let state = TileState {
                fields: Default::default(),
                image,
                title,
                lines: lines.iter().map(|l| parse_line(l)).collect(),
                progress,
                bg,
                fg,
                value: value.map(|v| match v.trim().parse::<f64>() {
                    Ok(n) if n.is_finite() => sd_proto::StateValue::Number(n),
                    _ => sd_proto::StateValue::Text(v),
                }),
            };
            state.validate().map_err(|e| e.to_string())?;
            LanClient::new(&url, token)?.push(&id, &state)?;
            println!("pushed {id}");
        }
        Cmd::Token(TokenCmd::Create { label, scopes }) => {
            match daemon(IpcRequest::CreateToken { label, scopes })? {
                IpcResponse::TokenCreated { token, info } => {
                    println!("{token}");
                    eprintln!(
                        "token {:?} for {:?}. This is the only time it is shown; store it now.",
                        info.label, info.scopes
                    );
                    let listen = match daemon(IpcRequest::Status) {
                        Ok(IpcResponse::Status { status }) => status.lan_listen,
                        _ => None,
                    };
                    match listen.as_deref().map(sd_client::reach_url) {
                        Some(Some(url)) if info.scopes.iter().any(|s| s == "herdr.*") => eprintln!(
                            "On the herdr machine: run herdr's \"rustdeck: connect\" action with URL {url}, \
                             or: rustdeck-herdr setup --url {url} --token <the token above>"
                        ),
                        Some(Some(url)) => eprintln!("Other machines push to {url}"),
                        Some(None) => eprintln!(
                            "The LAN API only listens on this machine; for other machines widen it: \
                             streamdeck-cli lan --listen 0.0.0.0:{} --allow <their address>",
                            sd_proto::DEFAULT_LAN_PORT
                        ),
                        None => eprintln!("The LAN API is off: streamdeck-cli lan --enable"),
                    }
                }
                r => return Err(format!("unexpected reply {r:?}")),
            }
        }
        Cmd::Token(TokenCmd::List) => match daemon(IpcRequest::ListTokens)? {
            IpcResponse::Tokens { tokens } => {
                if tokens.is_empty() {
                    println!("no tokens");
                }
                for t in tokens {
                    let used = t
                        .last_used
                        .map(|u| format!("last used {} ago", ago(since(u))))
                        .unwrap_or_else(|| "never used".into());
                    println!(
                        "{:<24} {:<30} created {} ago, {used}",
                        t.label,
                        t.scopes.join(","),
                        ago(since(t.created))
                    );
                }
            }
            r => return Err(format!("unexpected reply {r:?}")),
        },
        Cmd::Token(TokenCmd::Revoke { label }) => {
            daemon(IpcRequest::RevokeToken {
                label: label.clone(),
            })?;
            println!("revoked {label}");
        }
        Cmd::Asset(AssetCmd::Icons) => {
            for (name, _) in sd_render::icons::ICONS {
                println!("{name}");
            }
        }
        Cmd::Asset(AssetCmd::Add { file, icon, trim }) => {
            let bytes = match (file, icon) {
                (_, Some(name)) => sd_render::icons::get(&name)
                    .ok_or_else(|| format!("no built-in icon {name:?}; see `asset icons`"))?
                    .as_bytes()
                    .to_vec(),
                (Some(file), None) => read(&file)?,
                (None, None) => return Err("give a file or --icon".into()),
            };
            let data_b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            match daemon(IpcRequest::PutAsset {
                data_b64: data_b64.clone(),
            })? {
                IpcResponse::Asset { id } => println!("{id}"),
                IpcResponse::GifOverLimit { limit: l } => {
                    eprintln!(
                        "GIF has {} frames / {:.1} MB; the limit is {} frames / {} MB.",
                        l.frames,
                        l.bytes as f64 / 1048576.0,
                        l.max_frames,
                        l.max_bytes / 1048576
                    );
                    eprintln!(
                        "suggested loop: frames {}..{} (seam similarity {:.0}%)",
                        l.suggested_start,
                        l.suggested_end,
                        l.similarity * 100.0
                    );
                    if !trim {
                        return Err(
                            "not stored; rerun with --trim to store the suggested loop".into()
                        );
                    }
                    let req = IpcRequest::PutAssetTrimmed {
                        data_b64,
                        start: l.suggested_start,
                        end: l.suggested_end,
                    };
                    match daemon(req)? {
                        IpcResponse::Asset { id } => println!("{id}"),
                        r => return Err(format!("unexpected reply {r:?}")),
                    }
                }
                r => return Err(format!("unexpected reply {r:?}")),
            }
        }
        Cmd::Profile(ProfileCmd::List) => match daemon(IpcRequest::ListProfiles)? {
            IpcResponse::Profiles { names, active } => {
                for n in names {
                    println!("{} {n}", if n == active { "*" } else { " " });
                }
            }
            r => return Err(format!("unexpected reply {r:?}")),
        },
        Cmd::Profile(ProfileCmd::Show { name }) => match daemon(IpcRequest::GetProfile { name })? {
            IpcResponse::Profile { profile } => print!("{}", toml_pretty(&profile)?),
            r => return Err(format!("unexpected reply {r:?}")),
        },
        Cmd::Profile(ProfileCmd::Switch { name }) => {
            daemon(IpcRequest::SwitchProfile { name: name.clone() })?;
            println!("switched to {name}");
        }
        Cmd::Profile(ProfileCmd::MoveKey { from, to, profile }) => {
            let profile = match profile {
                Some(p) => p,
                None => match daemon(IpcRequest::GetProfile { name: None })? {
                    IpcResponse::Profile { profile } => profile.name,
                    r => return Err(format!("unexpected reply {r:?}")),
                },
            };
            daemon(IpcRequest::MoveKey {
                profile: profile.clone(),
                from,
                to,
            })?;
            println!("{profile}: key {from} → {to}");
        }
        Cmd::Profile(ProfileCmd::Delete { name }) => {
            daemon(IpcRequest::DeleteProfile { name: name.clone() })?;
            println!("deleted {name}");
        }
        Cmd::Profile(ProfileCmd::Export { name, file }) => {
            let path = absolute(&file)?;
            match daemon(IpcRequest::ExportProfile { name, path })? {
                IpcResponse::BackupInfo { info } => {
                    println!("wrote {} ({} image(s))", info.path.display(), info.assets);
                }
                r => return Err(format!("unexpected reply {r:?}")),
            }
        }
        Cmd::Profile(ProfileCmd::Import {
            file,
            name,
            replace,
        }) => {
            let path = absolute(&file)?;
            match daemon(IpcRequest::ImportProfile {
                path,
                name,
                replace,
            })? {
                IpcResponse::Imported { name } => println!("imported as profile {name}"),
                r => return Err(format!("unexpected reply {r:?}")),
            }
        }
    }
    Ok(())
}

fn print_live(tiles: &[sd_proto::ipc::LiveInfo]) {
    let mut decks: Vec<&str> = tiles
        .iter()
        .flat_map(|t| t.keys.iter().map(|k| k.deck.as_str()))
        .collect();
    decks.sort();
    decks.dedup();
    for t in tiles {
        let last = match &t.last {
            None => "never pushed".to_string(),
            Some(p) => {
                let what = match (&p.value, &p.title) {
                    (Some(v), _) => format!("value {}", v.as_text()),
                    (None, Some(t)) => format!("title {t:?}"),
                    (None, None) => "no value".into(),
                };
                let stale = if p.stale { " (stale)" } else { "" };
                format!("{} ago from {}, {what}{stale}", ago(p.secs_ago), p.source)
            }
        };
        let keys = if t.keys.is_empty() {
            "not on any key".to_string()
        } else {
            t.keys
                .iter()
                .map(|k| match decks.len() {
                    0 | 1 => format!("key {}", k.key),
                    _ => format!("{} key {}", k.deck, k.key),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        println!("{:<28} {last:<44} {keys}", t.id.as_str());
    }
}

/// Seconds from unix time `t` to now (0 if `t` is in the future).
fn since(t: u64) -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .saturating_sub(t)
}

fn ago(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

fn print_decks(decks: &[sd_proto::ipc::DeckInfo], current: Option<&str>) {
    for d in decks {
        println!(
            "{} {:<24} {:<18} {}x{}  profile {:?}  {}  id {}",
            if Some(d.id.as_str()) == current {
                "*"
            } else {
                " "
            },
            d.name.as_deref().unwrap_or("(no name)"),
            d.model,
            d.cols,
            d.rows,
            d.profile.as_str(),
            if d.connected { "attached" } else { "unplugged" },
            d.id
        );
    }
}

fn decks(c: DecksCmd) -> Result<(), String> {
    // These name their deck themselves; --deck doesn't apply.
    let plain = |req: IpcRequest| -> Result<IpcResponse, String> {
        let mut cl = IpcClient::connect(&Paths::from_env())
            .map_err(|_| "the daemon (streamdeckd) is not running".to_string())?;
        match cl.request(&req).map_err(|e| format!("daemon: {e}"))? {
            IpcResponse::Error { message } => Err(message),
            r => Ok(r),
        }
    };
    match c {
        DecksCmd::List => match plain(IpcRequest::ListDecks)? {
            IpcResponse::Decks { decks } if decks.is_empty() => {
                println!("no deck seen yet")
            }
            IpcResponse::Decks { decks } => print_decks(&decks, None),
            r => return Err(format!("unexpected reply {r:?}")),
        },
        DecksCmd::Rename { deck, name } => {
            plain(IpcRequest::RenameDeck { deck, name })?;
        }
        DecksCmd::Forget {
            deck: Some(deck), ..
        } => {
            plain(IpcRequest::ForgetDeck { deck })?;
        }
        DecksCmd::Forget { deck: None, .. } => {
            let decks = match plain(IpcRequest::ListDecks)? {
                IpcResponse::Decks { decks } => decks,
                r => return Err(format!("unexpected reply {r:?}")),
            };
            let gone: Vec<_> = decks.into_iter().filter(|d| !d.connected).collect();
            if gone.is_empty() {
                println!("every known deck is attached; nothing to forget");
            }
            for d in gone {
                plain(IpcRequest::ForgetDeck { deck: d.id.clone() })?;
                println!("forgot {} ({})", d.label(), d.model);
            }
        }
    }
    Ok(())
}

fn autostart(c: AutostartCmd) -> Result<(), String> {
    use sd_config::autostart;
    let err = |e: std::io::Error| e.to_string();
    match c {
        AutostartCmd::Enable => {
            let program = if cfg!(windows) {
                "rustdeck-tray.exe"
            } else {
                "streamdeckd"
            };
            let exe = std::env::current_exe().map_err(err)?;
            let target = exe.with_file_name(program);
            if !target.exists() {
                return Err(format!(
                    "{} not found; install it next to streamdeck-cli",
                    target.display()
                ));
            }
            let home = std::env::var_os("RUSTDECK_HOME").map(PathBuf::from);
            let log = Paths::from_env().data.join("logs").join("streamdeckd.log");
            let entry = autostart::Entry::new(target, home.as_deref());
            println!("{}", autostart::enable(&entry, &log).map_err(err)?);
        }
        AutostartCmd::Disable => {
            if autostart::disable().map_err(err)? {
                println!("removed {}", autostart::location());
            } else {
                println!("autostart was not enabled");
            }
        }
        AutostartCmd::Status => {
            let on = autostart::is_enabled().map_err(err)?;
            println!(
                "autostart: {} ({})",
                if on { "enabled" } else { "disabled" },
                autostart::location()
            );
        }
    }
    Ok(())
}

fn toml_pretty(p: &sd_proto::Profile) -> Result<String, String> {
    toml::to_string_pretty(p).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn focus_cmd(cmd: FocusCmd) -> Result<(), String> {
    use sd_proto::focus::{same_app, FocusRule};
    let mut s = match daemon(IpcRequest::GetSettings)? {
        IpcResponse::Settings { settings } => settings,
        r => return Err(format!("unexpected reply {r:?}")),
    };
    let deck = DECK.get().cloned().flatten();
    let profile = |p: &str| ProfileName::new(p).map_err(|e| e.to_string());
    let same = |r: &FocusRule, app: &str| same_app(&r.app, app) && r.deck == deck;
    match cmd {
        FocusCmd::List => {
            let f = &s.focus;
            if f.rules.is_empty() {
                println!("no app rules");
            }
            for r in &f.rules {
                match &r.deck {
                    Some(d) => println!("{} → {} (deck {d})", r.app, r.profile),
                    None => println!("{} → {}", r.app, r.profile),
                }
            }
            match &f.fallback {
                Some(p) => println!("any other app → {p}"),
                None => println!("any other app: no switch"),
            }
            if let IpcResponse::Focus {
                supported,
                current,
                recent,
            } = daemon(IpcRequest::GetFocus)?
            {
                if !supported {
                    println!("(the daemon can't see which app has the focus here: it can on Windows and on Linux with X11, not with simulated decks)");
                }
                if let Some(c) = current {
                    println!("focused now: {c}");
                }
                if !recent.is_empty() {
                    println!("lately: {}", recent.join(", "));
                }
            }
            return Ok(());
        }
        FocusCmd::Add { app, profile: p } => {
            let rule = FocusRule {
                app: app.trim().to_string(),
                profile: profile(&p)?,
                deck: deck.clone(),
            };
            match s.focus.rules.iter_mut().find(|r| same(r, &app)) {
                Some(r) => *r = rule,
                None => s.focus.rules.push(rule),
            }
        }
        FocusCmd::Remove { app } => {
            let before = s.focus.rules.len();
            s.focus.rules.retain(|r| !same(r, &app));
            if s.focus.rules.len() == before {
                return Err(format!("no rule for {app}"));
            }
        }
        FocusCmd::Fallback { profile: p, none } => {
            s.focus.fallback = match (p, none) {
                (_, true) | (None, _) => None,
                (Some(p), false) => Some(profile(&p)?),
            };
        }
    }
    s.focus.validate()?;
    daemon(IpcRequest::PutSettings { settings: s })?;
    println!("saved");
    Ok(())
}

fn source_cmd(cmd: SourceCmd) -> Result<(), String> {
    use sd_proto::{Source, SourceKind};
    let mut s = match daemon(IpcRequest::GetSettings)? {
        IpcResponse::Settings { settings } => settings,
        r => return Err(format!("unexpected reply {r:?}")),
    };
    match cmd {
        SourceCmd::List => {
            if s.sources.is_empty() {
                println!("no sources (add one with `streamdeck-cli source add`)");
            }
            for src in &s.sources {
                println!("{:<20} {}", src.tile.as_str(), src.summary());
            }
            return Ok(());
        }
        SourceCmd::Remove { tile } => {
            let before = s.sources.len();
            s.sources.retain(|x| x.tile.as_str() != tile);
            if s.sources.len() == before {
                return Err(format!("no source feeds {tile}"));
            }
            daemon(IpcRequest::PutSettings { settings: s })?;
            println!("{tile}: source removed (its last state stays until something else pushes)");
        }
        SourceCmd::Add {
            tile,
            http,
            clock,
            cpu,
            memory,
            gpu,
            gpu_memory,
            disk,
            command,
            shell,
            timeout,
            value,
            headers,
            line,
            max,
            fields,
            time,
            date,
            title,
            every,
        } => {
            let tile = TileId::new(tile).map_err(|e| e.to_string())?;
            // (clap's `requires` doesn't hold for an argument in a group.)
            if command.is_none() && (shell || timeout.is_some()) {
                return Err("--shell and --timeout go with --command".into());
            }
            let kind = if let Some(url) = http {
                let mut h = std::collections::BTreeMap::new();
                for x in headers {
                    let (k, v) = x
                        .split_once(':')
                        .ok_or_else(|| format!("header {x:?}: want `Name: value`"))?;
                    h.insert(k.trim().to_string(), v.trim().to_string());
                }
                SourceKind::Http {
                    url,
                    value,
                    headers: h,
                    line,
                    max,
                    fields: field_map(&fields)?,
                }
            } else if let Some(cmdline) = command {
                SourceKind::Command {
                    argv: if shell {
                        // One string for the shell to read.
                        vec![cmdline]
                    } else {
                        sd_proto::cmdline::split_command_line(&cmdline)?
                    },
                    shell,
                    value,
                    line,
                    max,
                    fields: field_map(&fields)?,
                    timeout_secs: timeout,
                }
            } else if clock {
                SourceKind::Clock { time, date }
            } else if cpu {
                SourceKind::Cpu
            } else if memory {
                SourceKind::Memory
            } else if gpu {
                SourceKind::Gpu
            } else if gpu_memory {
                SourceKind::GpuMemory
            } else {
                SourceKind::Disk {
                    path: disk.filter(|d| !d.is_empty()),
                }
            };
            let src = Source {
                tile: tile.clone(),
                kind,
                title,
                every_secs: every,
            };
            src.validate().map_err(|e| e.to_string())?;
            let summary = src.summary();
            match s.sources.iter_mut().find(|x| x.tile == tile) {
                Some(old) => *old = src,
                None => s.sources.push(src),
            }
            daemon(IpcRequest::PutSettings { settings: s })?;
            println!("{tile}: {summary}");
        }
    }
    Ok(())
}

/// `name=/pointer` pairs from `--field`.
fn field_map(pairs: &[String]) -> Result<std::collections::BTreeMap<String, String>, String> {
    pairs
        .iter()
        .map(|p| {
            p.split_once('=')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .ok_or_else(|| format!("--field {p:?}: want name=/json/pointer"))
        })
        .collect()
}
