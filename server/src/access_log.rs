//! One log line per request: method, path, status, time taken and the
//! visitor's address. API calls and page loads are logged at info; audio,
//! the app's own files and other static files at debug, so a lesson's dozens
//! of downloads don't drown the rest. Query strings aren't logged.

use crate::client_ip;
use crate::state::AppState;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use std::time::Instant;

/// Whether a request is worth an info line.
fn notable(path: &str) -> bool {
    if path.starts_with("/api/audio/") {
        return false;
    }
    // API calls, and page loads (app routes have no file extension).
    path.starts_with("/api/") || !path.rsplit('/').next().unwrap_or_default().contains('.')
}

pub async fn log(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let client = client_ip::of(req.headers(), req.extensions(), &state.cfg.trusted_proxies)
        .map_or_else(|| "-".into(), |ip| ip.to_string());
    let resp = next.run(req).await;
    let status = resp.status().as_u16();
    let ms = start.elapsed().as_millis();
    if notable(&path) || status >= 500 {
        tracing::info!("{method} {path} {status} {ms}ms {client}");
    } else {
        tracing::debug!("{method} {path} {status} {ms}ms {client}");
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::notable;

    #[test]
    fn what_gets_an_info_line() {
        assert!(notable("/api/lesson/es-a1-01/0"));
        assert!(notable("/"));
        assert!(notable("/lesson/es-a1-01/0"));
        assert!(!notable("/api/audio/abc.mp3"));
        assert!(!notable("/lingo-app-1a2b.wasm"));
        assert!(!notable("/sw.js"));
    }
}
