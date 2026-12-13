//! One log line per request: method, path, status, time taken and the
//! visitor's address. API calls and page loads are logged at info; audio,
//! the app's own files and other static files at debug, so a lesson's dozens
//! of downloads don't drown the rest. Query strings aren't logged.

use axum::extract::{ConnectInfo, Request};
use axum::middleware::Next;
use axum::response::Response;
use std::net::SocketAddr;
use std::time::Instant;

/// Whether a request is worth an info line.
fn notable(path: &str) -> bool {
    if path.starts_with("/api/audio/") {
        return false;
    }
    // API calls, and page loads (app routes have no file extension).
    path.starts_with("/api/") || !path.rsplit('/').next().unwrap_or_default().contains('.')
}

/// The visitor's address: Cloudflare's tunnel passes it in a header,
/// otherwise it's the connecting peer.
fn client(req: &Request) -> String {
    req.headers()
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            req.extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0.ip().to_string())
        })
        .unwrap_or_else(|| "-".into())
}

pub async fn log(req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let client = client(&req);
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
