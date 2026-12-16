//! Session (token + user) and theme, persisted in localStorage.

use leptos::prelude::*;
use lingo_core::api::{AuthResp, UserInfo};
use std::cell::Cell;

const TOKEN_KEY: &str = "lingo.token";
const USER_KEY: &str = "lingo.user";
const THEME_KEY: &str = "lingo.theme";
const COURSE_KEY: &str = "lingo.course";
const REMINDER_KEY: &str = "lingo.reminder";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

pub(crate) fn read(key: &str) -> Option<String> {
    storage()?.get_item(key).ok().flatten()
}

pub(crate) fn write(key: &str, value: Option<&str>) {
    if let Some(s) = storage() {
        let _ = match value {
            Some(v) => s.set_item(key, v),
            None => s.remove_item(key),
        };
    }
}

pub fn token() -> Option<String> {
    read(TOKEN_KEY).filter(|t| !t.is_empty())
}

/// The stored user, only if a token is stored too.
pub fn stored_user() -> Option<UserInfo> {
    token()?;
    serde_json::from_str(&read(USER_KEY)?).ok()
}

/// The signed-in user, shared by the whole app.
#[derive(Clone, Copy)]
pub struct Auth(pub RwSignal<Option<UserInfo>>);

thread_local! {
    static AUTH: Cell<Option<RwSignal<Option<UserInfo>>>> = const { Cell::new(None) };
}

/// Create the global auth signal from storage and provide it as context.
pub fn init_auth() -> Auth {
    let signal = RwSignal::new(stored_user());
    AUTH.with(|a| a.set(Some(signal)));
    provide_context(Auth(signal));
    Auth(signal)
}

pub fn use_auth() -> RwSignal<Option<UserInfo>> {
    expect_context::<Auth>().0
}

pub fn save_session(resp: &AuthResp) {
    // Cached lessons belong to whoever was logged in before.
    crate::sync::clear_caches();
    write(TOKEN_KEY, Some(&resp.token));
    write(USER_KEY, serde_json::to_string(&resp.user).ok().as_deref());
    if let Some(sig) = AUTH.with(Cell::get) {
        sig.set(Some(resp.user.clone()));
    }
}

/// Forget the session; protected pages then redirect to /login.
pub fn clear_session() {
    write(TOKEN_KEY, None);
    write(USER_KEY, None);
    if let Some(sig) = AUTH.with(Cell::get) {
        sig.set(None);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Theme::System => "System",
            Theme::Light => "Light",
            Theme::Dark => "Dark",
        }
    }

    fn attr(self) -> Option<&'static str> {
        match self {
            Theme::System => None,
            Theme::Light => Some("light"),
            Theme::Dark => Some("dark"),
        }
    }
}

/// The course being studied on this device (Spanish until one is chosen).
pub fn course_lang() -> lingo_core::Lang {
    read(COURSE_KEY)
        .and_then(|c| c.parse().ok())
        .unwrap_or(lingo_core::Lang::Es)
}

pub fn set_course_lang(lang: lingo_core::Lang) {
    write(COURSE_KEY, Some(lang.code()));
}

pub fn theme() -> Theme {
    match read(THEME_KEY).as_deref() {
        Some("light") => Theme::Light,
        Some("dark") => Theme::Dark,
        _ => Theme::System,
    }
}

pub fn set_theme(theme: Theme) {
    write(THEME_KEY, theme.attr());
    apply_theme();
}

/// Set `data-theme` on `<html>` from the stored preference.
pub fn apply_theme() {
    let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    else {
        return;
    };
    let _ = match theme().attr() {
        Some(t) => root.set_attribute("data-theme", t),
        None => root.remove_attribute("data-theme"),
    };
}

/// The daily reminder time (hour, minute) on this device, if it's on.
pub fn reminder() -> Option<(u32, u32)> {
    let v = read(REMINDER_KEY)?;
    let (h, m) = v.split_once(':')?;
    let (h, m) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

pub fn set_reminder(at: Option<(u32, u32)>) {
    let v = at.map(|(h, m)| format!("{h:02}:{m:02}"));
    write(REMINDER_KEY, v.as_deref());
}

/// Exercises a learner may not be able to do: listening (listen and type)
/// and speaking (listen and repeat). Turned off on this device, they're
/// shown as a word bank into English instead (`Exercise::as_word_bank`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sense {
    Listening,
    Speaking,
}

/// How long "Can't listen now" and "Can't speak now" last.
pub const OFF_FOR_MS: i64 = 60 * 60 * 1000;

/// Whether a sense is off: for good, or until a time (ms).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Off {
    Always,
    Until(i64),
}

impl Sense {
    /// The sense an exercise kind needs, if it's one that can be turned off.
    pub fn of(kind: lingo_core::exercise::Kind) -> Option<Sense> {
        use lingo_core::exercise::Kind;
        match kind {
            Kind::ListenType => Some(Sense::Listening),
            Kind::ListenRepeat => Some(Sense::Speaking),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Sense::Listening => "lingo.no_listening",
            Sense::Speaking => "lingo.no_speaking",
        }
    }
}

/// How a sense is off right now, if it is.
pub fn off(sense: Sense) -> Option<Off> {
    match read(sense.key())?.as_str() {
        "always" => Some(Off::Always),
        t => t
            .parse::<i64>()
            .ok()
            .filter(|&until| crate::util::now_ms() < until)
            .map(Off::Until),
    }
}

pub fn set_off(sense: Sense, off: Option<Off>) {
    let v = match off {
        Some(Off::Always) => Some("always".to_string()),
        Some(Off::Until(t)) => Some(t.to_string()),
        None => None,
    };
    write(sense.key(), v.as_deref());
}
