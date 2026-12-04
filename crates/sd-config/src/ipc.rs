//! Local IPC endpoint discovery and a blocking client.
//!
//! - Unix (Linux/macOS): a Unix socket at `<runtime>/ipc.sock` inside a 0700
//!   directory; file permissions are the access control.
//! - Windows: loopback TCP on an ephemeral port. The daemon writes
//!   `<runtime>/ipc.json` (`{port, key}`) into the user's profile, and a client
//!   must send the key as its first line. The LAN API never shares this listener.
//!
//! Wire format: newline-delimited JSON, one [`IpcRequest`] then one
//! [`IpcResponse`], repeated on the same connection.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sd_proto::ipc::{IpcRequest, IpcResponse};
use serde::{Deserialize, Serialize};

use crate::Paths;

/// Largest request line the daemon accepts (assets travel as base64).
pub const MAX_REQUEST_BYTES: usize = 24 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TcpEndpoint {
    pub port: u16,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    Unix(PathBuf),
    Tcp { addr: SocketAddr, key: String },
}

pub fn socket_path(paths: &Paths) -> PathBuf {
    paths.runtime.join("ipc.sock")
}

pub fn endpoint_file(paths: &Paths) -> PathBuf {
    paths.runtime.join("ipc.json")
}

/// Whether this platform uses the Unix-socket transport by default.
pub const fn default_is_unix() -> bool {
    cfg!(unix)
}

/// Where a running daemon can be reached.
pub fn discover(paths: &Paths) -> std::io::Result<Endpoint> {
    let file = endpoint_file(paths);
    if !default_is_unix() || file.is_file() {
        if let Ok(ep) = read_tcp_endpoint(&file) {
            return Ok(Endpoint::Tcp {
                addr: SocketAddr::from(([127, 0, 0, 1], ep.port)),
                key: ep.key,
            });
        }
    }
    let sock = socket_path(paths);
    if default_is_unix() && sock.exists() {
        return Ok(Endpoint::Unix(sock));
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!(
            "no running daemon found (looked in {})",
            paths.runtime.display()
        ),
    ))
}

pub fn read_tcp_endpoint(file: &Path) -> std::io::Result<TcpEndpoint> {
    let b = std::fs::read(file)?;
    serde_json::from_slice(&b).map_err(std::io::Error::other)
}

pub fn write_tcp_endpoint(paths: &Paths, ep: &TcpEndpoint) -> std::io::Result<()> {
    crate::private_dir(&paths.runtime)?;
    let b = serde_json::to_vec(ep).map_err(std::io::Error::other)?;
    crate::atomic::write_atomic_private(&endpoint_file(paths), &b)
}

/// Prepare the runtime dir (0700) and remove a stale socket file.
pub fn prepare_unix_socket(paths: &Paths) -> std::io::Result<PathBuf> {
    crate::private_dir(&paths.runtime)?;
    let p = socket_path(paths);
    if p.exists() {
        std::fs::remove_file(&p)?;
    }
    Ok(p)
}

/// Fresh random key for the TCP transport.
pub fn random_key() -> std::io::Result<String> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(crate::hex(&raw))
}

pub struct IpcClient {
    reader: BufReader<Box<dyn Read + Send>>,
    writer: Box<dyn Write + Send>,
}

impl IpcClient {
    pub fn connect(paths: &Paths) -> std::io::Result<IpcClient> {
        Self::connect_to(&discover(paths)?)
    }

    pub fn connect_to(ep: &Endpoint) -> std::io::Result<IpcClient> {
        match ep {
            #[cfg(unix)]
            Endpoint::Unix(p) => {
                let s = std::os::unix::net::UnixStream::connect(p)?;
                let r = s.try_clone()?;
                Ok(IpcClient {
                    reader: BufReader::new(Box::new(r)),
                    writer: Box::new(s),
                })
            }
            #[cfg(not(unix))]
            Endpoint::Unix(_) => Err(std::io::Error::other("unix sockets unsupported on this OS")),
            Endpoint::Tcp { addr, key } => {
                let s = TcpStream::connect_timeout(addr, Duration::from_secs(3))?;
                s.set_nodelay(true)?;
                let r = s.try_clone()?;
                let mut c = IpcClient {
                    reader: BufReader::new(Box::new(r)),
                    writer: Box::new(s),
                };
                c.writer.write_all(key.as_bytes())?;
                c.writer.write_all(b"\n")?;
                Ok(c)
            }
        }
    }

    pub fn request(&mut self, req: &IpcRequest) -> std::io::Result<IpcResponse> {
        let mut line = serde_json::to_vec(req).map_err(std::io::Error::other)?;
        line.push(b'\n');
        self.writer.write_all(&line)?;
        self.writer.flush()?;
        let mut buf = String::new();
        if self.reader.read_line(&mut buf)? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "daemon closed the connection",
            ));
        }
        serde_json::from_str(&buf).map_err(std::io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_endpoint_file_round_trip_and_discovery() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        assert!(discover(&paths).is_err());
        let ep = TcpEndpoint {
            port: 4242,
            key: random_key().unwrap(),
        };
        write_tcp_endpoint(&paths, &ep).unwrap();
        assert_eq!(read_tcp_endpoint(&endpoint_file(&paths)).unwrap(), ep);
        match discover(&paths).unwrap() {
            Endpoint::Tcp { addr, key } => {
                assert_eq!(addr.port(), 4242);
                assert!(addr.ip().is_loopback());
                assert_eq!(key.len(), 64);
            }
            other => panic!("{other:?}"),
        }
    }
}
