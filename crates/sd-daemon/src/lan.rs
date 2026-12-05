//! The LAN API. **State only**: these three routes are the entire network
//! surface. No route can run an action or change config (AGENTS.md invariant,
//! enforced here in routing and covered by tests).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use sd_proto::api::{ErrorBody, LanStatus, LiveTileInfo, TokenInfo};
use sd_proto::{TileId, TileState};

use crate::core::Daemon;

pub const MAX_BODY: usize = 2 * 1024 * 1024;
/// Per-tile token bucket: sustained rate and burst.
pub const RATE_PER_SEC: f64 = 4.0;
pub const RATE_BURST: f64 = 8.0;

pub fn router(d: Arc<Daemon>, allow: Vec<sd_proto::ipc::AllowNet>) -> Router {
    let allow = Arc::new(allow);
    Router::new()
        .route("/api/v1/status", get(status))
        .route("/api/v1/tiles", get(list_tiles))
        .route("/api/v1/tiles/{id}/state", post(push_state))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(axum::middleware::from_fn(
            move |peer: axum::extract::ConnectInfo<std::net::SocketAddr>,
                  req: axum::extract::Request,
                  next: axum::middleware::Next| {
                let allow = allow.clone();
                async move {
                    // Before anything else, the token included.
                    if !sd_proto::ipc::lan_allows(&allow, peer.0.ip()) {
                        return error(
                            StatusCode::FORBIDDEN,
                            format!("{} is not in lan.allow", peer.0.ip()),
                        );
                    }
                    next.run(req).await
                }
            },
        ))
        .with_state(d)
}

#[derive(Default)]
pub struct RateLimiter {
    buckets: HashMap<TileId, (f64, Instant)>,
}

impl RateLimiter {
    pub fn allow(&mut self, id: &TileId, now: Instant) -> bool {
        if self.buckets.len() > 4096 {
            self.buckets
                .retain(|_, (_, t)| now.duration_since(*t).as_secs() < 60);
        }
        let (tokens, last) = self.buckets.entry(id.clone()).or_insert((RATE_BURST, now));
        *tokens =
            (*tokens + now.duration_since(*last).as_secs_f64() * RATE_PER_SEC).min(RATE_BURST);
        *last = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

fn error(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(ErrorBody { error: msg.into() })).into_response()
}

fn presented_token(h: &HeaderMap) -> Option<&str> {
    if let Some(v) = h.get("x-streamdeck-token").and_then(|v| v.to_str().ok()) {
        return Some(v.trim());
    }
    let auth = h.get("authorization")?.to_str().ok()?;
    let (scheme, tok) = auth.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| tok.trim())
}

fn authenticate(d: &Daemon, h: &HeaderMap) -> Result<TokenInfo, Response> {
    let Some(tok) = presented_token(h) else {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "missing token (Authorization: Bearer <token>)",
        ));
    };
    d.core()
        .tokens
        .verify(tok)
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "invalid token"))
}

async fn status(State(d): State<Arc<Daemon>>) -> Json<LanStatus> {
    let c = d.core();
    Json(LanStatus {
        version: env!("CARGO_PKG_VERSION").into(),
        device_connected: c.any_attached(),
        key_count: c.decks[c.default_deck()].kind.key_count(),
        uptime_secs: c.uptime().as_secs(),
    })
}

async fn list_tiles(State(d): State<Arc<Daemon>>, headers: HeaderMap) -> Response {
    let token = match authenticate(&d, &headers) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let c = d.core();
    // Every deck's live tiles; a tile id on two decks is listed once.
    let mut tiles: Vec<LiveTileInfo> = Vec::new();
    for deck in &c.decks {
        for (id, key) in deck.profile.live_ids() {
            if token.allows(id) && !tiles.iter().any(|t| &t.id == id) {
                tiles.push(LiveTileInfo {
                    id: id.clone(),
                    key,
                });
            }
        }
    }
    Json(tiles).into_response()
}

async fn push_state(
    State(d): State<Arc<Daemon>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // Authenticate, and refuse an oversized declared length, before reading
    // any of the body: an unauthenticated client can't make us buffer it.
    let token = match authenticate(&d, &headers) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let declared = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > MAX_BODY as u64) {
        return too_large();
    }
    let Ok(id) = TileId::new(id) else {
        return error(StatusCode::BAD_REQUEST, "bad tile id");
    };
    if !token.allows(&id) {
        return error(
            StatusCode::FORBIDDEN,
            format!("token {:?} may not update {id}", token.label),
        );
    }
    if d.core().settings.sources.iter().any(|s| s.tile == id) {
        return error(
            StatusCode::CONFLICT,
            format!("{id} is fed by a built-in source on the deck's machine"),
        );
    }
    // Still capped while reading, for chunked bodies with no Content-Length.
    let Ok(body) = axum::body::to_bytes(body, MAX_BODY).await else {
        return too_large();
    };
    let state: TileState = match serde_json::from_slice(&body) {
        Ok(s) => s,
        Err(e) => {
            return error(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("bad tile state: {e}"),
            )
        }
    };
    {
        let mut c = d.core();
        if !c.rate.allow(&id, Instant::now()) {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                format!("rate limit: {RATE_PER_SEC}/s per tile"),
            );
        }
        if let Err(e) = c.push_live(id, state, &token.label) {
            let code = if e.starts_with("too many") {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            };
            return error(code, e);
        }
    }
    d.refresh.notify_one();
    StatusCode::NO_CONTENT.into_response()
}

fn too_large() -> Response {
    error(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("body over {MAX_BODY} bytes"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn bucket_bursts_then_refills() {
        let mut r = RateLimiter::default();
        let id = TileId::new("a").unwrap();
        let t0 = Instant::now();
        for _ in 0..8 {
            assert!(r.allow(&id, t0));
        }
        assert!(!r.allow(&id, t0));
        assert!(r.allow(&id, t0 + Duration::from_millis(260)));
        let other = TileId::new("b").unwrap();
        assert!(r.allow(&other, t0), "buckets are per tile");
    }

    #[test]
    fn token_header_forms() {
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer sd1_abc".parse().unwrap());
        assert_eq!(presented_token(&h), Some("sd1_abc"));
        let mut h = HeaderMap::new();
        h.insert("authorization", "Basic xyz".parse().unwrap());
        assert_eq!(presented_token(&h), None);
        let mut h = HeaderMap::new();
        h.insert("x-streamdeck-token", "sd1_q".parse().unwrap());
        assert_eq!(presented_token(&h), Some("sd1_q"));
    }
}
