use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use sd_cli::{direct, gif};
use sd_config::ipc::IpcClient;
use sd_config::Paths;
use sd_proto::ipc::{IpcRequest, IpcResponse};
use sd_proto::{Fit, Label};

#[derive(Parser)]
#[command(
    name = "streamdeck-cli",
    version,
    about = "rustdeck command-line client"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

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
    /// Check animated GIFs against the key limits, and trim them.
    #[command(subcommand)]
    Gif(GifCmd),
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

fn read(p: &PathBuf) -> Result<Vec<u8>, String> {
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn ipc(req: IpcRequest) -> Result<Option<IpcResponse>, String> {
    let Ok(mut c) = IpcClient::connect(&Paths::from_env()) else {
        return Ok(None);
    };
    match c.request(&req).map_err(|e| format!("daemon: {e}"))? {
        IpcResponse::Error { message } => Err(message),
        r => Ok(Some(r)),
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.cmd {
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
    }
    Ok(())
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
