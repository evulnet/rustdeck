//! rustdeck LAN API client (`streamdeck-cli push-tile`, the herdr bridge).
//! Kept small on purpose: a pusher shouldn't need the device or image code.

use sd_proto::api::{ErrorBody, LanStatus};
use sd_proto::{TileId, TileState};

pub const URL_ENV: &str = "STREAMDECK_URL";
pub const TOKEN_ENV: &str = "STREAMDECK_TOKEN";

/// The URL other machines should use for a LAN API listening on `listen`
/// (`ip:port`). `None` when it only listens on loopback. For a wildcard
/// address (`0.0.0.0`), this machine's address on the default route: found by
/// "connecting" a UDP socket, which sends nothing.
pub fn reach_url(listen: &str) -> Option<String> {
    let addr: std::net::SocketAddr = listen.parse().ok()?;
    let ip = addr.ip();
    if ip.is_loopback() {
        return None;
    }
    if !ip.is_unspecified() {
        return Some(format!("http://{addr}"));
    }
    let routed = || {
        let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        // A documentation address: nothing is sent; this only picks a route.
        s.connect("192.0.2.1:9").ok()?;
        s.local_addr().ok().map(|a| a.ip())
    };
    Some(match routed() {
        Some(ip) => format!("http://{}", std::net::SocketAddr::new(ip, addr.port())),
        None => format!("http://<this machine>:{}", addr.port()),
    })
}

pub fn default_url() -> String {
    std::env::var(URL_ENV)
        .unwrap_or_else(|_| format!("http://127.0.0.1:{}", sd_proto::DEFAULT_LAN_PORT))
}

pub struct LanClient {
    base: String,
    token: Option<String>,
    agent: ureq::Agent,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into()
}

impl LanClient {
    pub fn new(base: &str, token: Option<String>) -> Result<LanClient, String> {
        let base = base
            .trim_end_matches('/')
            .trim_end_matches("/api/v1")
            .to_string();
        if base.starts_with("https://") {
            return Err("https is not supported yet (LAN v1 is plain HTTP + token)".into());
        }
        if !base.starts_with("http://") {
            return Err(format!("bad url {base:?}: want http://host:port"));
        }
        Ok(LanClient {
            base,
            token,
            agent: agent(),
        })
    }

    pub fn push(&self, id: &TileId, state: &TileState) -> Result<(), String> {
        let token = self
            .token
            .as_deref()
            .ok_or(format!("no token: pass --token or set {TOKEN_ENV}"))?;
        let body = serde_json::to_string(state).map_err(|e| e.to_string())?;
        let mut r = self
            .agent
            .post(format!("{}/api/v1/tiles/{id}/state", self.base))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .send(body.as_str())
            .map_err(|e| format!("{}: {e}", self.base))?;
        let code = r.status().as_u16();
        if code == 204 {
            return Ok(());
        }
        let text = r.body_mut().read_to_string().unwrap_or_default();
        let msg = serde_json::from_str::<ErrorBody>(&text)
            .map(|e| e.error)
            .unwrap_or(text);
        Err(format!("HTTP {code}: {msg}"))
    }

    pub fn status(&self) -> Result<LanStatus, String> {
        let mut r = self
            .agent
            .get(format!("{}/api/v1/status", self.base))
            .call()
            .map_err(|e| format!("{}: {e}", self.base))?;
        if r.status().as_u16() != 200 {
            return Err(format!("HTTP {}", r.status()));
        }
        let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reach_url_for_listen_addresses() {
        assert_eq!(reach_url("127.0.0.1:20520"), None);
        assert_eq!(reach_url("[::1]:20520"), None);
        assert_eq!(
            reach_url("198.51.100.7:20520").as_deref(),
            Some("http://198.51.100.7:20520")
        );
        assert_eq!(reach_url("nonsense"), None);
    }
}
