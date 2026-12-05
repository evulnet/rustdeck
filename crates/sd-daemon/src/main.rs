use std::path::PathBuf;

use clap::Parser;
use sd_config::Paths;
use sd_daemon::{start, IpcMode, Options};

#[derive(Parser)]
#[command(
    name = "streamdeckd",
    version,
    about = "rustdeck daemon: owns the Stream Deck"
)]
struct Args {
    /// Keep all config/data/runtime files under this directory
    /// (default: the per-OS locations, or $RUSTDECK_HOME).
    #[arg(long)]
    home: Option<PathBuf>,
    /// Run against a simulated deck (no hardware needed).
    #[arg(long)]
    mock: bool,
    /// With --mock: write key-NN.png previews to this directory.
    #[arg(long, requires = "mock")]
    mock_dump: Option<PathBuf>,
    /// With --mock: the simulated decks, comma-separated (mk2, xl, mini),
    /// e.g. `mk2,xl` for two decks. Their ids are mock-1, mock-2, ...
    #[arg(long, requires = "mock", default_value = "mk2", alias = "mock-model")]
    mock_decks: String,
    /// List the attached decks (hardware id, model) without opening them, and exit.
    #[arg(long)]
    list_decks: bool,
    /// Serve IPC on loopback TCP + key file even where Unix sockets exist.
    #[arg(long)]
    ipc_tcp: bool,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let a = Args::parse();
    if a.list_decks {
        return list_decks();
    }
    let mut mocks = Vec::new();
    if a.mock {
        for (i, m) in a.mock_decks.split(',').map(str::trim).enumerate() {
            let Some(kind) = sd_hw::Kind::from_slug(m) else {
                eprintln!("--mock-decks: unknown model {m:?} (mk2, xl, mini)");
                return std::process::ExitCode::from(2);
            };
            let serial = format!("MOCK{:04}", i + 1);
            mocks.push(sd_hw::mock::MockTransport::new(kind).with_identity("mock", &serial));
        }
    }
    let paths = a.home.map(Paths::under).unwrap_or_else(Paths::from_env);
    eprintln!(
        "streamdeckd {} — config {}",
        env!("CARGO_PKG_VERSION"),
        paths.config.display()
    );
    let opts = Options {
        paths,
        mock: mocks,
        mock_dump: a.mock_dump,
        ipc: if a.ipc_tcp {
            IpcMode::Tcp
        } else {
            IpcMode::platform_default()
        },
    };
    let running = match start(opts).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let _ = tokio::signal::ctrl_c().await;
    eprintln!("shutting down");
    running.shutdown();
    // Give the device thread a moment to reset the deck.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    std::process::ExitCode::SUCCESS
}

fn list_decks() -> std::process::ExitCode {
    match sd_hw::hid::enumerate() {
        Ok(decks) if decks.is_empty() => {
            println!("no Stream Deck attached");
            std::process::ExitCode::SUCCESS
        }
        Ok(decks) => {
            for d in decks {
                println!(
                    "{}  {} ({:04x}:{:04x})",
                    d.id,
                    d.kind.name(),
                    d.vendor_id,
                    d.product_id
                );
            }
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cannot list HID devices: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
