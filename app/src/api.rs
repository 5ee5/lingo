//! HTTP calls to the server (`/api/...`, same origin).
//!
//! Errors are returned as user-facing strings. A 401 on an authenticated
//! call clears the stored session, which sends the user to /login.

use gloo_net::http::{Method, RequestBuilder, Response};
use lingo_core::api::ApiError;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::store;

pub type ApiResult<T> = Result<T, String>;

fn builder(method: Method, path: &str) -> (RequestBuilder, bool) {
    let mut b = RequestBuilder::new(path).method(method);
    let token = store::token();
    if let Some(t) = &token {
        b = b.header("Authorization", &format!("Bearer {t}"));
    }
    (b, token.is_some())
}

async fn send(method: Method, path: &str, body: Option<String>) -> ApiResult<Response> {
    let (b, had_token) = builder(method, path);
    let req = match body {
        Some(json) => b.header("Content-Type", "application/json").body(json),
        None => b.build(),
    }
    .map_err(|e| e.to_string())?;
    let resp = req
        .send()
        .await
        .map_err(|_| "Could not reach the server. Check your connection.".to_string())?;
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

fn encode<B: Serialize + ?Sized>(body: &B) -> ApiResult<String> {
    serde_json::to_string(body).map_err(|e| e.to_string())
}

pub async fn get<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    json(send(Method::GET, path, None).await?).await
}

pub async fn post<B: Serialize + ?Sized, T: DeserializeOwned>(
    path: &str,
    body: &B,
) -> ApiResult<T> {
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

/// POST with a body; the response body is ignored.
pub async fn post_ok<B: Serialize + ?Sized>(path: &str, body: &B) -> ApiResult<()> {
    send(Method::POST, path, Some(encode(body)?))
        .await
        .map(|_| ())
}

pub async fn put_ok<B: Serialize + ?Sized>(path: &str, body: &B) -> ApiResult<()> {
    send(Method::PUT, path, Some(encode(body)?))
        .await
        .map(|_| ())
}

pub async fn delete_ok(path: &str) -> ApiResult<()> {
    send(Method::DELETE, path, None).await.map(|_| ())
}

/// `GET /api/progress` for the learner's current time zone.
pub fn progress_path() -> String {
    format!("/api/progress?tz={}", crate::util::tz_offset_min())
}

/// Percent-encode a path segment.
pub fn seg(s: &str) -> String {
    String::from(js_sys::encode_uri_component(s))
}
