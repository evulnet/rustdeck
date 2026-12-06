//! `streamdeckd`: owns the device, renders tiles, serves local IPC (GUI/CLI,
//! full control) and the LAN API (tile state only).

pub mod actions;
pub mod core;
pub mod device;
pub mod focus;
pub mod ipc;
pub mod lan;
pub mod render;
pub mod saved;
pub mod sources;
pub mod tls;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sd_config::Paths;
use tokio::task::JoinHandle;

pub use crate::core::{Core, Daemon};
pub use crate::ipc::IpcMode;

pub struct Options {
    pub paths: Paths,
    /// Simulated decks instead of real hardware (empty = real hardware). They
    /// get the ids `mock-1`, `mock-2`, … in this order.
    pub mock: Vec<sd_hw::mock::MockTransport>,
    /// Write `key-NN.png` previews here after each render (handy with `mock`).
    pub mock_dump: Option<PathBuf>,
    pub ipc: IpcMode,
}

pub struct Running {
    pub daemon: Arc<Daemon>,
    tasks: Vec<JoinHandle<()>>,
}

impl Running {
    /// Stop tasks, reset the deck to its idle screen, remove the IPC endpoint.
    pub fn shutdown(self) {
        for t in &self.tasks {
            t.abort();
        }
        if let Err(e) = self.daemon.core().tokens.flush() {
            eprintln!("tokens: {e}");
        }
        self.daemon.core().save_live();
        self.daemon.device.shutdown();
        let paths = self.daemon.core().paths.clone();
        let _ = std::fs::remove_file(sd_config::ipc::socket_path(&paths));
        let _ = std::fs::remove_file(sd_config::ipc::endpoint_file(&paths));
    }
}

/// Whether a daemon already answers IPC for `paths`. A stale socket or
/// endpoint file doesn't count; a probe that hangs gives up after 2 s.
pub async fn already_running(paths: &sd_config::Paths) -> bool {
    let paths = paths.clone();
    let probe = tokio::task::spawn_blocking(move || {
        sd_config::ipc::IpcClient::connect(&paths)
            .and_then(|mut c| c.request(&sd_proto::ipc::IpcRequest::Status))
            .is_ok_and(|r| matches!(r, sd_proto::ipc::IpcResponse::Status { .. }))
    });
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(2), probe).await,
        Ok(Ok(true))
    )
}

pub async fn start(opts: Options) -> std::io::Result<Running> {
    // One daemon per config: a second would steal the IPC endpoint and fight
    // over the deck.
    if already_running(&opts.paths).await {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "streamdeckd is already running for this config",
        ));
    }
    let core = Core::load(opts.paths).map_err(std::io::Error::other)?;
    // Simulated decks (tests, trying things out) don't follow the real
    // focus; SimulateFocus stands in.
    let watch_focus = opts.mock.is_empty();
    let (ev_tx, ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let handle = if opts.mock.is_empty() {
        device::spawn(device::HidConnector::default(), ev_tx)
    } else {
        let decks = opts
            .mock
            .into_iter()
            .enumerate()
            .map(|(i, m)| (format!("mock-{}", i + 1), m))
            .collect();
        device::spawn(device::MockConnector(decks), ev_tx)
    };
    let d = Daemon::new(core, handle, opts.mock_dump);
    if watch_focus {
        focus::spawn(d.clone());
    }
    let serve_ipc = ipc::bind(d.clone(), opts.ipc).await?;
    let mut tasks = vec![
        tokio::spawn(d.clone().event_loop(ev_rx)),
        tokio::spawn(d.clone().render_loop()),
        tokio::spawn(serve_ipc),
        tokio::spawn(lan_supervisor(d.clone())),
        tokio::spawn(sources::supervisor(d.clone())),
    ];
    let idler = d.clone();
    tasks.push(tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            idler.dim_idle();
        }
    }));
    let ticker = d.clone();
    tasks.push(tokio::spawn(async move {
        // Every few seconds: re-render keys that just went stale, and save
        // live states; every 30 s, token last-used times.
        let mut last_stale = Vec::new();
        let mut n = 0u64;
        loop {
            n += 1;
            tokio::time::sleep(TICK).await;
            let changed = {
                let mut c = ticker.core();
                let now = std::time::SystemTime::now();
                let stale: Vec<_> = c
                    .decks
                    .iter()
                    .map(|dk| c.stale_ids(&dk.profile, now))
                    .collect();
                let changed = stale != last_stale;
                last_stale = stale;
                c.save_live();
                if n.is_multiple_of(6) {
                    if let Err(e) = c.tokens.flush() {
                        eprintln!("tokens: {e}");
                    }
                }
                changed
            };
            if changed {
                ticker.refresh.notify_one();
            }
        }
    }));
    d.refresh.notify_one();
    Ok(Running { daemon: d, tasks })
}

/// How often the daemon checks for stale live tiles and saves live states.
const TICK: Duration = Duration::from_secs(5);

const LAN_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

/// Runs the LAN listener per settings; rebinds when `lan_restart` fires.
async fn lan_supervisor(d: Arc<Daemon>) {
    loop {
        let (lan, tls_dir) = {
            let c = d.core();
            (c.settings.lan.clone(), c.paths.tls_dir())
        };
        let mut server = None;
        // HTTPS asked for but not to be had: nothing is served, rather than
        // plain HTTP the user turned off.
        let tls = match lan.tls.then(|| tls::load(&lan, &tls_dir)) {
            Some(Err(e)) => {
                eprintln!("lan: HTTPS: {e}; LAN API off");
                d.lan_restart.notified().await;
                continue;
            }
            Some(Ok(t)) => Some(t),
            None => None,
        };
        if lan.enabled {
            match lan.listen.parse::<SocketAddr>() {
                Err(_) => eprintln!("lan: bad listen address {:?}; LAN API off", lan.listen),
                Ok(addr) => match tokio::net::TcpListener::bind(addr).await {
                    Err(e) => {
                        // Often transient: another process briefly holding the
                        // port, or (Windows) a Hyper-V/WSL port reservation at
                        // boot. Retry quietly until it frees up or settings change.
                        eprintln!(
                            "lan: cannot listen on {addr}: {e}; retrying every {}s",
                            LAN_RETRY.as_secs()
                        );
                        let d2 = d.clone();
                        server = Some(tokio::spawn(async move {
                            loop {
                                tokio::time::sleep(LAN_RETRY).await;
                                if tokio::net::TcpListener::bind(addr).await.is_ok() {
                                    // The probe listener closes on drop; rebind for real.
                                    d2.lan_restart.notify_one();
                                    return;
                                }
                            }
                        }));
                    }
                    Ok(l) => {
                        let bound = l.local_addr().ok();
                        let scheme = if tls.is_some() { "https" } else { "http" };
                        if let Some(b) = bound {
                            if b.ip().is_loopback() {
                                eprintln!("lan: {scheme}://{b}/api/v1 (loopback only)");
                            } else if tls.is_some() {
                                eprintln!("lan: https://{b}/api/v1, reachable from the network (TLS, token auth; plain HTTP from this machine only)");
                            } else {
                                eprintln!("lan: http://{b}/api/v1, reachable from the network (plain HTTP, token auth)");
                            }
                        }
                        if let Some(p) = tls.as_ref().and_then(|t| t.pin.as_deref()) {
                            eprintln!("lan: certificate pin {p}");
                        }
                        {
                            let mut c = d.core();
                            c.lan_bound = bound;
                            c.lan_tls = tls.as_ref().map(|t| t.pin.clone());
                        }
                        // Validated when saved; a hand-edited bad entry fails closed.
                        let allow = match lan.allow_nets() {
                            Ok(a) => a,
                            Err(e) => {
                                eprintln!("lan: {e}; allowing loopback only");
                                vec![sd_proto::ipc::AllowNet::parse("127.0.0.1").unwrap()]
                            }
                        };
                        if !allow.is_empty() {
                            eprintln!("lan: allowed from {}", lan.allow.join(", "));
                        }
                        let router = lan::router(d.clone(), allow);
                        server = Some(match tls {
                            Some(t) => tokio::spawn(tls::serve(l, router, t.config)),
                            None => {
                                let app =
                                    router.into_make_service_with_connect_info::<SocketAddr>();
                                tokio::spawn(async move {
                                    if let Err(e) = axum::serve(l, app).await {
                                        eprintln!("lan: server error: {e}");
                                    }
                                })
                            }
                        });
                    }
                },
            }
        } else {
            eprintln!("lan: disabled");
        }
        d.lan_restart.notified().await;
        if let Some(s) = server {
            s.abort();
        }
        let mut c = d.core();
        c.lan_bound = None;
        c.lan_tls = None;
    }
}
