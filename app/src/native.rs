//! Things only the Android app can do: daily reminders, its version, and
//! opening links in the phone's browser.
//!
//! The app runs the same web build inside Tauri, which adds
//! `window.__TAURI_INTERNALS__`; its commands are in `src-tauri/src/lib.rs`.

use leptos::task::spawn_local;
use lingo_core::progress::Progress;
use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::{store, util};

#[wasm_bindgen(inline_js = r#"
export function in_app() {
  return !!window.__TAURI_INTERNALS__;
}
export function invoke(cmd, args) {
  return window.__TAURI_INTERNALS__.invoke(cmd, JSON.parse(args));
}
"#)]
extern "C" {
    /// Whether this page runs inside the Android app.
    pub fn in_app() -> bool;
    #[wasm_bindgen(catch)]
    async fn invoke(cmd: &str, args: &str) -> Result<JsValue, JsValue>;
}

/// How many days ahead reminders are scheduled. They're renewed whenever the
/// app is opened, so they stop by themselves after two weeks away.
const DAYS: i32 = 14;

async fn call<A: Serialize>(cmd: &str, args: &A) -> Result<JsValue, String> {
    let args = serde_json::to_string(args).map_err(|e| e.to_string())?;
    invoke(cmd, &args)
        .await
        .map_err(|e| e.as_string().unwrap_or_else(|| "The app could not do that.".into()))
}

/// The installed app's version, such as "0.3.0".
pub async fn app_version() -> Option<String> {
    call("plugin:app|version", &serde_json::json!({}))
        .await
        .ok()?
        .as_string()
}

/// Open a link in the phone's browser (only github.com links are allowed,
/// see `src-tauri/capabilities/default.json`).
pub async fn open_url(url: &str) -> Result<(), String> {
    call("plugin:opener|open_url", &serde_json::json!({ "url": url }))
        .await
        .map(|_| ())
}

/// Ask to show notifications. True if they're allowed.
pub async fn allow_notifications() -> bool {
    matches!(call("reminder_permission", &serde_json::json!({})).await, Ok(v) if v.as_bool() == Some(true))
}

#[derive(Serialize)]
struct Reminders {
    at: Vec<f64>,
    title: String,
    body: String,
}

/// Times (ms) for the next `DAYS` days at `hh:mm` local time, leaving out
/// today when its goal is already met.
fn times(hh: u32, mm: u32, now: f64, goal_met: bool) -> Vec<f64> {
    let today = js_sys::Date::new(&JsValue::from_f64(now));
    (0..DAYS)
        .filter(|&d| d > 0 || !goal_met)
        .map(|d| {
            js_sys::Date::new_with_year_month_day_hr_min(
                today.get_full_year(),
                today.get_month() as i32,
                today.get_date() as i32 + d,
                hh as i32,
                mm as i32,
            )
            .get_time()
        })
        .filter(|&t| t > now + 60_000.0)
        .collect()
}

/// Bring the scheduled reminders in line with the setting and today's
/// progress: called when the home page loads and when the setting changes.
pub fn refresh_reminders(progress: &Progress) {
    if !in_app() {
        return;
    }
    let at = match store::reminder() {
        Some((hh, mm)) => times(
            hh,
            mm,
            util::now_ms() as f64,
            progress.today_xp >= progress.daily_goal.max(1),
        ),
        None => Vec::new(),
    };
    let lang = progress.course.unwrap_or_else(store::course_lang);
    let reminders = Reminders {
        at,
        title: "Time for today's lesson".into(),
        body: format!("A few minutes of {} keeps your streak going.", lang.name()),
    };
    spawn_local(async move {
        let _ = call("set_reminders", &reminders).await;
    });
}
