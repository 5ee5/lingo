//! Tells the Android app's user when a newer version has been released.
//!
//! The release workflow builds the APK with `LINGO_REPO` set to its GitHub
//! repository (`owner/name`). The app then asks GitHub for the latest release
//! at most every `CHECK_EVERY_MS`, and when it's newer than the installed
//! version the home page shows a banner that opens the APK download in the
//! phone's browser. The web app, and APKs built without `LINGO_REPO`, never
//! check.

use leptos::prelude::*;
use leptos::task::spawn_local;
use lingo_core::version::is_newer;
use serde::{Deserialize, Serialize};

use crate::{native, store, util};

/// The last answer from GitHub, so most app starts don't ask again.
const LATEST_KEY: &str = "lingo.update.latest";
/// The version the user said "Later" to, and until when.
const SNOOZED_KEY: &str = "lingo.update.snoozed";
const CHECK_EVERY_MS: i64 = 12 * 60 * 60 * 1000;
const SNOOZE_MS: i64 = 3 * 24 * 60 * 60 * 1000;

#[derive(Clone, Serialize, Deserialize)]
struct Release {
    version: String,
    /// The APK download, or the release page if it has no APK.
    url: String,
}

#[derive(Serialize, Deserialize)]
struct Checked {
    at: i64,
    release: Option<Release>,
}

#[derive(Serialize, Deserialize)]
struct Snoozed {
    version: String,
    until: i64,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Clone)]
struct Update {
    release: Release,
    installed: String,
}

fn repo() -> Option<&'static str> {
    option_env!("LINGO_REPO").map(str::trim).filter(|r| !r.is_empty())
}

fn load<T: for<'de> Deserialize<'de>>(key: &str) -> Option<T> {
    serde_json::from_str(&store::read(key)?).ok()
}

fn save<T: Serialize>(key: &str, value: &T) {
    store::write(key, serde_json::to_string(value).ok().as_deref());
}

/// The latest release on GitHub: None if GitHub couldn't be reached,
/// Some(None) if it answered without one (no release yet, rate limited).
async fn fetch_latest(repo: &str) -> Option<Option<Release>> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = gloo_net::http::Request::get(&url).send().await.ok()?;
    if !resp.ok() {
        return Some(None);
    }
    let Ok(r) = resp.json::<GhRelease>().await else {
        return Some(None);
    };
    let url = r
        .assets
        .into_iter()
        .find(|a| a.name.ends_with(".apk"))
        .map(|a| a.browser_download_url)
        .unwrap_or(r.html_url);
    let version = r.tag_name.trim_start_matches('v').to_string();
    Some(Some(Release { version, url }))
}

/// A newer release the user hasn't put off, if there is one.
async fn available() -> Option<Update> {
    let repo = repo()?;
    if !native::in_app() {
        return None;
    }
    let installed = native::app_version().await?;
    let now = util::now_ms();
    let cached = load::<Checked>(LATEST_KEY);
    let fresh = cached
        .as_ref()
        .is_some_and(|c| c.at <= now && now - c.at < CHECK_EVERY_MS);
    let release = if fresh {
        cached?.release
    } else {
        match fetch_latest(repo).await {
            Some(release) => {
                save(
                    LATEST_KEY,
                    &Checked {
                        at: now,
                        release: release.clone(),
                    },
                );
                release
            }
            None => cached?.release,
        }
    }?;
    if !is_newer(&release.version, &installed) {
        return None;
    }
    let snoozed = load::<Snoozed>(SNOOZED_KEY).is_some_and(|s| s.version == release.version && now < s.until);
    (!snoozed).then_some(Update { release, installed })
}

/// "Lingo 0.3.0 is available", with buttons to download it or be reminded later.
#[component]
pub fn UpdateBanner() -> impl IntoView {
    let update = LocalResource::new(available);
    let hidden = RwSignal::new(false);
    let failed = RwSignal::new(false);
    move || {
        let Update { release, installed } = update.get().flatten()?;
        if hidden.get() {
            return None;
        }
        let url = release.url.clone();
        let download = move |_| {
            let url = url.clone();
            spawn_local(async move {
                failed.set(native::open_url(&url).await.is_err());
            });
        };
        let version = release.version.clone();
        let later = move |_| {
            save(
                SNOOZED_KEY,
                &Snoozed {
                    version: version.clone(),
                    until: util::now_ms() + SNOOZE_MS,
                },
            );
            hidden.set(true);
        };
        Some(view! {
            <aside class="update" aria-label="App update">
                <div class="update-text">
                    <strong>{format!("Lingo {} is available", release.version)}</strong>
                    <span class="muted small">
                        {format!(
                            "You have {installed}. Download it, then open the file to install. Your progress is kept."
                        )}
                    </span>
                    <Show when=move || failed.get()>
                        <span class="error-text small">
                            "Couldn't open the browser. Find it under Releases on the app's GitHub page."
                        </span>
                    </Show>
                </div>
                <div class="update-actions">
                    <button class="btn btn-primary btn-small" on:click=download>"Download"</button>
                    <button class="btn btn-ghost btn-small" on:click=later>"Later"</button>
                </div>
            </aside>
        })
    }
}
