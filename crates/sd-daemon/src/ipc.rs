//! Local IPC server (see `sd_config::ipc` for the transport rules).

use std::sync::Arc;

use sd_config::ipc::{self as ep, MAX_REQUEST_BYTES};
use sd_proto::ipc::{IpcRequest, IpcResponse};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::core::Daemon;

/// Which transport to serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcMode {
    Unix,
    Tcp,
}

impl IpcMode {
    pub fn platform_default() -> IpcMode {
        if ep::default_is_unix() {
            IpcMode::Unix
        } else {
            IpcMode::Tcp
        }
    }
}

type Serve = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Bind the endpoint; returns a future that serves it forever.
pub async fn bind(d: Arc<Daemon>, mode: IpcMode) -> std::io::Result<Serve> {
    let paths = d.core().paths.clone();
    match mode {
        #[cfg(unix)]
        IpcMode::Unix => {
            let path = ep::prepare_unix_socket(&paths)?;
            let listener = tokio::net::UnixListener::bind(&path)?;
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            }
            eprintln!("ipc: unix socket {}", path.display());
            Ok(Box::pin(accept_unix(listener, d)))
        }
        #[cfg(not(unix))]
        IpcMode::Unix => Err(std::io::Error::other(
            "unix sockets are not available on this OS",
        )),
        IpcMode::Tcp => {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
            let port = listener.local_addr()?.port();
            let key = ep::random_key()?;
            ep::write_tcp_endpoint(
                &paths,
                &ep::TcpEndpoint {
                    port,
                    key: key.clone(),
                },
            )?;
            eprintln!(
                "ipc: 127.0.0.1:{port} (key in {})",
                ep::endpoint_file(&paths).display()
            );
            Ok(Box::pin(accept_tcp(listener, d, Arc::new(key))))
        }
    }
}

#[cfg(unix)]
async fn accept_unix(listener: tokio::net::UnixListener, d: Arc<Daemon>) {
    loop {
        let Ok((s, _)) = listener.accept().await else {
            continue;
        };
        let d = d.clone();
        tokio::spawn(async move {
            let (r, w) = s.into_split();
            serve_conn(d, r, w, None).await;
        });
    }
}

async fn accept_tcp(listener: tokio::net::TcpListener, d: Arc<Daemon>, key: Arc<String>) {
    loop {
        let Ok((s, peer)) = listener.accept().await else {
            continue;
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        let _ = s.set_nodelay(true);
        let (d, key) = (d.clone(), key.clone());
        tokio::spawn(async move {
            let (r, w) = s.into_split();
            serve_conn(d, r, w, Some(&key)).await;
        });
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn read_line(r: &mut BufReader<impl AsyncRead + Unpin>, max: usize) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let n = (&mut *r)
        .take(max as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await
        .ok()?;
    if n == 0 || buf.len() > max {
        return None;
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    Some(buf)
}

async fn serve_conn(
    d: Arc<Daemon>,
    r: impl AsyncRead + Unpin,
    mut w: impl AsyncWrite + Unpin,
    key: Option<&str>,
) {
    let mut r = BufReader::new(r);
    if let Some(key) = key {
        match read_line(&mut r, 128).await {
            Some(k) if ct_eq(k.trim_ascii(), key.as_bytes()) => {}
            _ => return,
        }
    }
    while let Some(line) = read_line(&mut r, MAX_REQUEST_BYTES).await {
        let resp = match serde_json::from_slice::<IpcRequest>(&line) {
            Ok(req) => d.handle(req).await,
            Err(e) => IpcResponse::Error {
                message: format!("bad request: {e}"),
            },
        };
        let mut out = serde_json::to_vec(&resp).unwrap_or_default();
        out.push(b'\n');
        if w.write_all(&out).await.is_err() || w.flush().await.is_err() {
            return;
        }
    }
}
