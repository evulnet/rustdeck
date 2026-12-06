//! Opt-in HTTPS for the LAN API (`lan.tls`): the server config, from your
//! own PEM files or a self-signed certificate made on first use, and the
//! accept loop that serves it.
//!
//! One port does both: a connection that opens with a TLS handshake gets
//! TLS; plain HTTP is answered only from loopback (so this machine's CLI,
//! which has no TLS, keeps working) and dropped from anywhere else.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ConnectInfo;
use base64::Engine;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use sd_proto::ipc::LanSettings;
use sha2::{Digest, Sha256};

/// How long a client gets to say anything, and to finish the handshake.
const HANDSHAKE: Duration = Duration::from_secs(10);

pub struct Tls {
    pub config: Arc<rustls::ServerConfig>,
    /// The self-signed key's pin (`sha256//…`); `None` for your own files.
    pub pin: Option<String>,
}

/// The server config `lan` asks for, making the self-signed certificate in
/// `dir` the first time.
pub fn load(lan: &LanSettings, dir: &Path) -> Result<Tls, String> {
    let (certs, key, pin) = match (&lan.tls_cert, &lan.tls_key) {
        (Some(c), Some(k)) => {
            let certs = CertificateDer::pem_file_iter(c)
                .and_then(|i| i.collect::<Result<Vec<_>, _>>())
                .map_err(|e| format!("{}: {e}", c.display()))?;
            let key =
                PrivateKeyDer::from_pem_file(k).map_err(|e| format!("{}: {e}", k.display()))?;
            (certs, key, None)
        }
        (None, None) => {
            let (cert_pem, key_pem) = self_signed(lan, dir)?;
            let certs = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("tls.crt: {e}"))?;
            let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
                .map_err(|e| format!("tls.key: {e}"))?;
            let kp = rcgen::KeyPair::from_pem(&key_pem).map_err(|e| format!("tls.key: {e}"))?;
            (
                certs,
                key,
                Some(pin(&rcgen::PublicKeyData::subject_public_key_info(&kp))),
            )
        }
        _ => return Err("lan.tls_cert and lan.tls_key go together".into()),
    };
    if certs.is_empty() {
        return Err("no certificate in the PEM file".into());
    }
    // ring, as for HTTP actions (deprecated only for lacking post-quantum
    // key exchange; it builds with just a C compiler on every OS).
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("certificate: {e}"))?;
    let mut config = config;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Tls {
        config: Arc::new(config),
        pin,
    })
}

/// curl's `--pinnedpubkey` form of a public key (DER SubjectPublicKeyInfo).
pub fn pin(spki_der: &[u8]) -> String {
    let h = Sha256::digest(spki_der);
    format!(
        "sha256//{}",
        base64::engine::general_purpose::STANDARD.encode(h)
    )
}

/// `dir/tls.crt` and `dir/tls.key`, made now if missing (the key readable by
/// this user only). Kept across restarts so clients' pins stay good.
fn self_signed(lan: &LanSettings, dir: &Path) -> Result<(String, String), String> {
    let (crt, key) = (dir.join("tls.crt"), dir.join("tls.key"));
    if let (Ok(c), Ok(k)) = (std::fs::read_to_string(&crt), std::fs::read_to_string(&key)) {
        return Ok((c, k));
    }
    let mut names = vec!["localhost".to_string(), "127.0.0.1".into(), "::1".into()];
    if let Ok(a) = lan.listen.parse::<SocketAddr>() {
        if !a.ip().is_unspecified() && !a.ip().is_loopback() {
            names.push(a.ip().to_string());
        }
    }
    let cert = rcgen::generate_simple_self_signed(names).map_err(|e| e.to_string())?;
    let (c, k) = (cert.cert.pem(), cert.signing_key.serialize_pem());
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    sd_config::atomic::write_atomic_private(&key, k.as_bytes())
        .map_err(|e| format!("{}: {e}", key.display()))?;
    sd_config::atomic::write_atomic(&crt, c.as_bytes())
        .map_err(|e| format!("{}: {e}", crt.display()))?;
    Ok((c, k))
}

/// Serve `app` on `listener`: TLS for whoever starts a handshake, plain
/// HTTP for loopback only.
pub async fn serve(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    tls: Arc<rustls::ServerConfig>,
) {
    let acceptor = tokio_rustls::TlsAcceptor::from(tls);
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                eprintln!("lan: accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let (acceptor, app) = (acceptor.clone(), app.clone());
        tokio::spawn(async move {
            let mut first = [0u8; 1];
            let n = match tokio::time::timeout(HANDSHAKE, stream.peek(&mut first)).await {
                Ok(Ok(n)) => n,
                _ => return,
            };
            match how(n == 1 && first[0] == 0x16, peer) {
                How::Tls => {
                    if let Ok(Ok(s)) =
                        tokio::time::timeout(HANDSHAKE, acceptor.accept(stream)).await
                    {
                        connection(s, peer, app).await
                    }
                }
                How::Plain => connection(stream, peer, app).await,
                // Plain HTTP from another machine: dropped, as if nothing listened.
                How::Drop => {}
            }
        });
    }
}

#[derive(Debug, PartialEq)]
enum How {
    Tls,
    Plain,
    Drop,
}

/// What to do with a connection: `handshake` if its first byte is 0x16 (a
/// TLS handshake record).
fn how(handshake: bool, peer: SocketAddr) -> How {
    if handshake {
        How::Tls
    } else if peer.ip().is_loopback() {
        How::Plain
    } else {
        How::Drop
    }
}

async fn connection<S>(io: S, peer: SocketAddr, app: axum::Router)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use hyper_util::service::TowerToHyperService;
    // What axum's connect-info would give: the allow list and rate limits
    // read it.
    let svc = TowerToHyperService::new(app.layer(axum::Extension(ConnectInfo(peer))));
    let _ = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
        .serve_connection_with_upgrades(TokioIo::new(io), svc)
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_only_from_this_machine() {
        let at = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert_eq!(how(true, at("192.0.2.7:5000")), How::Tls);
        assert_eq!(how(false, at("192.0.2.7:5000")), How::Drop);
        assert_eq!(how(false, at("127.0.0.1:5000")), How::Plain);
        assert_eq!(how(false, at("[::1]:5000")), How::Plain);
        assert_eq!(how(true, at("127.0.0.1:5000")), How::Tls);
    }

    #[test]
    fn own_files_must_come_in_pairs_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let lan = LanSettings {
            tls: true,
            tls_cert: Some(dir.path().join("missing.pem")),
            ..Default::default()
        };
        assert!(load(&lan, dir.path()).is_err());
        let lan = LanSettings {
            tls_key: Some(dir.path().join("k.pem")),
            ..lan
        };
        let e = load(&lan, dir.path()).err().unwrap();
        assert!(e.contains("missing.pem"), "{e}");
        // Self-signed: made once, then the same.
        let lan = LanSettings {
            tls: true,
            ..Default::default()
        };
        let a = load(&lan, dir.path()).unwrap().pin;
        let b = load(&lan, dir.path()).unwrap().pin;
        assert!(a.is_some() && a == b);
    }
}
