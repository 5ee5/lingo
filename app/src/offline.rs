//! Offline copies of lessons, stories, practice sets and audio, kept in the
//! browser's Cache API.
//!
//! On the web the service worker (`sw.js`) does this for every request. Where
//! no service worker runs (the Android app, or the first visit before it takes
//! over) the page does the same itself, in the same caches under the same
//! keys, so either can read what the other stored.

use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = r#"
const API = "lingo-api-v1";
const AUDIO = "lingo-audio-v1";
// Matches sw.js: the server sends Vary: Origin (CORS).
const MATCH = { ignoreVary: true };
const CACHED_API = /^\/api\/(courses?|lesson|story|practice)(\/|$)/;

export function available() {
  return !!self.caches;
}

export function page_caching() {
  return !!self.caches && !(navigator.serviceWorker && navigator.serviceWorker.controller);
}

export function cached_path(url) {
  return CACHED_API.test(new URL(url, location.href).pathname);
}

// A response worth keeping: lessons and stories only once they're ready.
async function keepable(path, resp) {
  if (resp.status !== 200) return false;
  if (!/^\/api\/(lesson|story)\//.test(path)) return true;
  try {
    return (await resp.clone().json()).status === "ready";
  } catch (_) {
    return false;
  }
}

export async function cached_get(url, token) {
  const u = new URL(url, location.href);
  // ?retry=true asks the server to try again; it's the same content.
  const key = new URL(u);
  key.searchParams.delete("retry");
  const cache = await caches.open(API);
  try {
    const resp = await fetch(u.href, { headers: token ? { Authorization: "Bearer " + token } : {} });
    if (await keepable(u.pathname, resp)) await cache.put(key.href, resp.clone());
    return resp;
  } catch (e) {
    const hit = await cache.match(key.href, MATCH);
    if (hit) return hit;
    throw e;
  }
}

export async function keep_audio(url) {
  const u = new URL(url, location.href).href;
  const cache = await caches.open(AUDIO);
  if (await cache.match(u, MATCH)) return;
  const resp = await fetch(u);
  if (resp.status === 200) await cache.put(u, resp);
}

export async function audio_src(url) {
  const u = new URL(url, location.href).href;
  const hit = self.caches && (await caches.match(u, { cacheName: AUDIO, ...MATCH }));
  return hit ? URL.createObjectURL(await hit.blob()) : u;
}
"#)]
extern "C" {
    /// Whether the Cache API exists (it needs HTTPS or localhost).
    pub fn available() -> bool;
    /// Whether the page must cache by itself: the Cache API exists but no
    /// service worker controls the page.
    pub fn page_caching() -> bool;
    /// Whether responses for this URL are kept for offline use.
    pub fn cached_path(url: &str) -> bool;
    /// GET, network first, falling back to the last kept copy.
    #[wasm_bindgen(catch)]
    pub async fn cached_get(url: &str, token: Option<String>) -> Result<JsValue, JsValue>;
    /// Keep an audio file on the device unless it's already there.
    #[wasm_bindgen(catch)]
    pub async fn keep_audio(url: &str) -> Result<JsValue, JsValue>;
    /// A playable address for an audio file: a blob URL of the kept copy if
    /// there is one, otherwise the URL itself.
    #[wasm_bindgen(catch)]
    pub async fn audio_src(url: &str) -> Result<JsValue, JsValue>;
}
