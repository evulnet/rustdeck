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
    /// With --mock: which model to simulate.
    #[arg(long, requires = "mock", default_value = "mk2", value_parser = ["mk2", "xl", "mini"])]
    mock_model: String,
    /// Serve IPC on loopback TCP + key file even where Unix sockets exist.
    #[arg(long)]
    ipc_tcp: bool,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let a = Args::parse();
    let paths = a.home.map(Paths::under).unwrap_or_else(Paths::from_env);
    eprintln!(
        "streamdeckd {} — config {}",
        env!("CARGO_PKG_VERSION"),
        paths.config.display()
    );
    let opts = Options {
        paths,
        mock: a.mock.then(|| {
            let kind = sd_hw::Kind::from_slug(&a.mock_model).unwrap_or_default();
            sd_hw::mock::MockTransport::new(kind).with_identity("mock", "MOCK0001")
        }),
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
