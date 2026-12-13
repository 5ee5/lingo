//! Minimal Claude Messages API client over raw HTTP (there is no official
//! Rust SDK). Uses structured outputs so replies match a JSON schema, and
//! logs every call's tokens and estimated cost to `llm_calls`.

use crate::db::now_ms;
use anyhow::{Context, anyhow, bail};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::time::Duration;

const API_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

#[derive(Clone)]
pub struct Llm {
    http: reqwest::Client,
    api_key: String,
    base_url: String,
    pub model: String,
    db: SqlitePool,
}

/// One structured request.
pub struct Request<'a> {
    pub purpose: &'a str,
    pub user_id: Option<i64>,
    pub effort: &'a str,
    pub system: &'a str,
    pub prompt: String,
    pub schema: Value,
    pub max_tokens: u32,
}

/// USD per million tokens (input, output). Estimates for the cost log.
fn prices(model: &str) -> (f64, f64) {
    match model {
        m if m.starts_with("claude-opus-5-5") => (4.0, 20.0),
        m if m.starts_with("claude-opus") => (5.0, 25.0),
        m if m.starts_with("claude-sonnet-5-5") || m.starts_with("claude-sonnet-5") => (2.0, 10.0),
        m if m.starts_with("claude-sonnet") => (3.0, 15.0),
        m if m.starts_with("claude-haiku-5-5") => (0.1, 0.5),
        m if m.starts_with("claude-haiku") => (1.0, 5.0),
        m if m.starts_with("claude-fable") => (8.0, 40.0),
        _ => (5.0, 25.0),
    }
}

impl Llm {
    pub fn new(api_key: String, base_url: String, model: String, db: SqlitePool) -> anyhow::Result<Llm> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(600)).build()?;
        Ok(Llm {
            http,
            api_key,
            base_url,
            model,
            db,
        })
    }

    /// Send a request and parse the JSON reply into `T`.
    pub async fn structured<T: DeserializeOwned>(&self, req: Request<'_>) -> anyhow::Result<T> {
        let result = self.send(&req).await;
        let (model, input, output, outcome) = match &result {
            Ok((model, input, output, _)) => (model.clone(), *input, *output, Ok(())),
            Err((model, input, output, e)) => (model.clone(), *input, *output, Err(format!("{e:#}"))),
        };
        let (pin, pout) = prices(&model);
        let cost = input as f64 / 1e6 * pin + output as f64 / 1e6 * pout;
        let log = sqlx::query(
            "INSERT INTO llm_calls (user_id, purpose, model, input_tokens, output_tokens, cost_usd, ok, error, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(req.user_id)
        .bind(req.purpose)
        .bind(&model)
        .bind(input as i64)
        .bind(output as i64)
        .bind(cost)
        .bind(outcome.is_ok())
        .bind(outcome.as_ref().err())
        .bind(now_ms())
        .execute(&self.db)
        .await;
        if let Err(e) = log {
            tracing::error!("logging LLM call: {e}");
        }
        tracing::info!(
            purpose = req.purpose,
            model,
            input,
            output,
            cost = format!("${cost:.4}"),
            ok = outcome.is_ok(),
            "LLM call"
        );
        match result {
            Ok((_, _, _, text)) => {
                serde_json::from_str(&text).with_context(|| format!("reply is not valid JSON: {text}"))
            }
            Err((_, _, _, e)) => Err(e),
        }
    }

    /// Returns (model, input tokens, output tokens, text) or the error with whatever usage is known.
    async fn send(&self, req: &Request<'_>) -> Result<(String, u64, u64, String), (String, u64, u64, anyhow::Error)> {
        let body = json!({
            "model": self.model,
            "max_tokens": req.max_tokens,
            "system": req.system,
            "messages": [{"role": "user", "content": req.prompt}],
            "output_config": {
                "effort": req.effort,
                "format": {"type": "json_schema", "schema": req.schema},
            },
            "fallbacks": "default",
        });
        let fail = |e: anyhow::Error| (self.model.clone(), 0, 0, e);
        let resp = self
            .http
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .header("anthropic-beta", FALLBACK_BETA)
            .json(&body)
            .send()
            .await
            .map_err(|e| fail(anyhow!(e).context("calling the Claude API")))?;
        let status = resp.status();
        let value: Value = resp
            .json()
            .await
            .map_err(|e| fail(anyhow!(e).context("reading the Claude API reply")))?;
        if !status.is_success() {
            let msg = value["error"]["message"]
                .as_str()
                .unwrap_or("unknown error")
                .to_string();
            return Err(fail(anyhow!("Claude API returned {status}: {msg}")));
        }
        let model = value["model"].as_str().unwrap_or(&self.model).to_string();
        let usage = &value["usage"];
        let input = usage["input_tokens"].as_u64().unwrap_or(0)
            + usage["cache_creation_input_tokens"].as_u64().unwrap_or(0)
            + usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
        let output = usage["output_tokens"].as_u64().unwrap_or(0);
        let err = |e: anyhow::Error| (model.clone(), input, output, e);
        match value["stop_reason"].as_str() {
            Some("refusal") => return Err(err(anyhow!("the model declined the request"))),
            Some("max_tokens") => return Err(err(anyhow!("the reply was cut off at max_tokens"))),
            _ => {}
        }
        let text: String = value["content"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        if text.trim().is_empty() {
            return Err(err(anyhow!("the reply had no text")));
        }
        Ok((model, input, output, text))
    }
}

/// Convenience for callers that want a plain error when no key is configured.
pub fn require(llm: &Option<Llm>) -> anyhow::Result<&Llm> {
    match llm {
        Some(l) => Ok(l),
        None => bail!("ANTHROPIC_API_KEY is not set on the server"),
    }
}
