//! HTTP calls to the server (`/api/...`).
//!
//! The web app is served by the server itself, so paths are same-origin. The
//! Android app carries its own copy of the app and calls the server at the
//! address set with `LINGO_SERVER` when it was built.
//!
//! Errors are returned as user-facing strings. A 401 on an authenticated
//! call clears the stored session, which sends the user to /login.

use gloo_net::http::{Method, RequestBuilder, Response};
use lingo_core::api::ApiError;
use serde::Serialize;
use serde::de::DeserializeOwned;

use wasm_bindgen::JsCast;

use crate::{offline, store};

pub type ApiResult<T> = Result<T, String>;

const UNREACHABLE: &str = "Could not reach the server. Check your connection.";

/// The server's address (`https://host`), or "" when the server serves the app.
pub fn server() -> &'static str {
    option_env!("LINGO_SERVER").unwrap_or("").trim_end_matches('/')
}

/// Full URL for a server path such as `/api/courses`.
pub fn url(path: &str) -> String {
    format!("{}{path}", server())
}

/// A request body: JSON text, or a blob (such as a recording) sent as is.
enum Body {
    Json(String),
    Blob(web_sys::Blob),
}

async fn fetch(method: Method, url: &str, token: Option<String>, body: Option<Body>) -> ApiResult<Response> {
    if method == Method::GET && offline::page_caching() && offline::cached_path(url) {
        let raw = offline::cached_get(url, token)
            .await
            .map_err(|_| UNREACHABLE.to_string())?;
        return raw
            .dyn_into::<web_sys::Response>()
            .map(Response::from)
            .map_err(|_| "Unexpected response from server".to_string());
    }
    let mut b = RequestBuilder::new(url).method(method);
    if let Some(t) = &token {
        b = b.header("Authorization", &format!("Bearer {t}"));
    }
    let req = match body {
        Some(Body::Json(json)) => b.header("Content-Type", "application/json").body(json),
        Some(Body::Blob(blob)) => {
            let kind = blob.type_();
            let kind = if kind.is_empty() {
                "application/octet-stream".to_string()
            } else {
                kind
            };
            b.header("Content-Type", &kind).body(blob)
        }
        None => b.build(),
    }
    .map_err(|e| e.to_string())?;
    req.send().await.map_err(|_| UNREACHABLE.to_string())
}

async fn send(method: Method, path: &str, body: Option<Body>) -> ApiResult<Response> {
    let token = store::token();
    let had_token = token.is_some();
    let resp = fetch(method, &url(path), token, body).await?;
    if resp.ok() {
        return Ok(resp);
    }
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let message = serde_json::from_str::<ApiError>(&text)
        .map(|e| e.error)
        .ok()
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| match status {
            401 => "Please log in again.".to_string(),
            _ if text.trim().is_empty() || text.len() > 200 => format!("Server error ({status})"),
            _ => text.trim().to_string(),
        });
    if status == 401 && had_token {
        store::clear_session();
    }
    Err(message)
}

async fn json<T: DeserializeOwned>(resp: Response) -> ApiResult<T> {
    let text = resp.text().await.map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| format!("Unexpected response from server: {e}"))
}

fn encode<B: Serialize + ?Sized>(body: &B) -> ApiResult<Body> {
    serde_json::to_string(body).map(Body::Json).map_err(|e| e.to_string())
}

pub async fn get<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    json(send(Method::GET, path, None).await?).await
}

pub async fn post<B: Serialize + ?Sized, T: DeserializeOwned>(path: &str, body: &B) -> ApiResult<T> {
    json(send(Method::POST, path, Some(encode(body)?)).await?).await
}

/// POST without a body; the response body is ignored.
pub async fn post_empty(path: &str) -> ApiResult<()> {
    send(Method::POST, path, None).await.map(|_| ())
}

/// POST without a body, decoding the response.
pub async fn post_for<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    json(send(Method::POST, path, None).await?).await
}

/// POST a blob as the raw request body, decoding the response.
pub async fn post_blob<T: DeserializeOwned>(path: &str, blob: web_sys::Blob) -> ApiResult<T> {
    json(send(Method::POST, path, Some(Body::Blob(blob))).await?).await
}

/// POST with a body; the response body is ignored.
pub async fn post_ok<B: Serialize + ?Sized>(path: &str, body: &B) -> ApiResult<()> {
    send(Method::POST, path, Some(encode(body)?)).await.map(|_| ())
}

pub async fn put_ok<B: Serialize + ?Sized>(path: &str, body: &B) -> ApiResult<()> {
    send(Method::PUT, path, Some(encode(body)?)).await.map(|_| ())
}

pub async fn delete_ok(path: &str) -> ApiResult<()> {
    send(Method::DELETE, path, None).await.map(|_| ())
}

/// Percent-encode a path segment.
pub fn seg(s: &str) -> String {
    String::from(js_sys::encode_uri_component(s))
}
