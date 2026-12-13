//! Small browser helpers: time, randomness, audio, events.

use lingo_core::events::{Event, EventKind};
use wasm_bindgen::{JsCast, JsValue};

pub fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

/// Minutes east of UTC (the opposite sign of `getTimezoneOffset`).
pub fn tz_offset_min() -> i32 {
    -(js_sys::Date::new_0().get_timezone_offset() as i32)
}

/// A new progress event with a fresh UUID, stamped now.
pub fn new_event(kind: EventKind) -> Event {
    Event {
        id: uuid::Uuid::new_v4().to_string(),
        at: now_ms(),
        tz_offset_min: tz_offset_min(),
        kind,
    }
}

pub async fn sleep_ms(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Fisher–Yates shuffle using `Math.random`.
pub fn shuffle<T>(v: &mut [T]) {
    for i in (1..v.len()).rev() {
        let j = (js_sys::Math::random() * (i + 1) as f64) as usize;
        v.swap(i, j.min(i));
    }
}

pub fn audio_url(id: &str) -> String {
    crate::api::url(&format!("/api/audio/{}.mp3", crate::api::seg(id)))
}

/// Play an audio file; errors (e.g. autoplay blocked) are ignored.
///
/// Without a service worker the kept copy (if any) is played from the cache,
/// so audio works offline in the Android app too.
pub fn play_audio(url: &str) {
    if !crate::offline::page_caching() {
        start_audio(url);
        return;
    }
    let url = url.to_string();
    wasm_bindgen_futures::spawn_local(async move {
        let src = crate::offline::audio_src(&url).await.ok().and_then(|v| v.as_string());
        let src = src.unwrap_or(url);
        if let Some(audio) = start_audio(&src)
            && src.starts_with("blob:")
        {
            let revoke = wasm_bindgen::closure::Closure::once_into_js(move || {
                let _ = web_sys::Url::revoke_object_url(&src);
            });
            let _ = audio.add_event_listener_with_callback("ended", revoke.unchecked_ref());
        }
    });
}

fn start_audio(src: &str) -> Option<web_sys::HtmlAudioElement> {
    let audio = web_sys::HtmlAudioElement::new_with_src(src).ok()?;
    if let Ok(p) = audio.play() {
        // Await it so a rejection doesn't surface as an uncaught error.
        wasm_bindgen_futures::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(p).await;
        });
    }
    Some(audio)
}

/// Local date as `YYYY-MM-DD` for a Unix-ms timestamp.
pub fn fmt_date(ms: i64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    format!("{:04}-{:02}-{:02}", d.get_full_year(), d.get_month() + 1, d.get_date())
}

/// Local date and time as `YYYY-MM-DD HH:MM`.
pub fn fmt_datetime(ms: i64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    format!("{} {:02}:{:02}", fmt_date(ms), d.get_hours(), d.get_minutes())
}

/// Short weekday name for an ISO date (`YYYY-MM-DD`).
pub fn weekday(iso: &str) -> &'static str {
    const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let d = js_sys::Date::new(&JsValue::from_str(&format!("{iso}T12:00:00Z")));
    NAMES.get(d.get_utc_day() as usize).copied().unwrap_or("")
}

pub fn copy_to_clipboard(text: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.navigator().clipboard().write_text(text);
    }
}

pub fn confirm(message: &str) -> bool {
    web_sys::window()
        .and_then(|w| w.confirm_with_message(message).ok())
        .unwrap_or(false)
}

pub fn fmt_usd(v: f64) -> String {
    if v != 0.0 && v.abs() < 0.01 {
        format!("${v:.4}")
    } else {
        format!("${v:.2}")
    }
}
