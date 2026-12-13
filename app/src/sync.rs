//! The learner's event log on this device, kept in IndexedDB and synced with
//! the server by union merge on event ID.
//!
//! New events go into the local log and an outbox at once, so finishing a
//! lesson works offline; the outbox is sent whenever the server can be
//! reached. Progress is computed here from the local log with the same
//! reducers the server uses.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use leptos::task::spawn_local;
use lingo_core::api::{EventsResp, SyncResp};
use lingo_core::events::Event;
use lingo_core::progress::{self, Progress};
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

use crate::{api, store, util};

#[wasm_bindgen(inline_js = r#"
let dbp = null;
function db() {
  if (!dbp) {
    dbp = new Promise((resolve, reject) => {
      const r = indexedDB.open("lingo", 1);
      r.onupgradeneeded = () => r.result.createObjectStore("kv");
      r.onsuccess = () => resolve(r.result);
      r.onerror = () => { dbp = null; reject(r.error); };
    });
  }
  return dbp;
}
function req(mode, f) {
  return db().then(d => new Promise((resolve, reject) => {
    const r = f(d.transaction("kv", mode).objectStore("kv"));
    r.onsuccess = () => resolve(r.result === undefined ? null : r.result);
    r.onerror = () => reject(r.error);
  }));
}
export function kv_get(key) { return req("readonly", s => s.get(key)); }
export function kv_set(key, value) { return req("readwrite", s => s.put(value, key)); }
export async function kv_clear_caches() {
  if (self.caches) for (const k of await caches.keys()) if (k.startsWith("lingo-api")) await caches.delete(k);
}
export async function kv_clear() {
  await req("readwrite", s => s.clear());
  await kv_clear_caches();
}
"#)]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn kv_get(key: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn kv_set(key: &str, value: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn kv_clear() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn kv_clear_caches() -> Result<JsValue, JsValue>;
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Log {
    events: Vec<Event>,
    /// IDs of events the server hasn't acknowledged yet.
    outbox: Vec<String>,
    /// The server's sync cursor; 0 = never synced.
    cursor: i64,
}

thread_local! {
    /// The loaded log, with the ID of the user it belongs to.
    static LOG: RefCell<Option<(i64, Log)>> = const { RefCell::new(None) };
    static SYNCING: Cell<bool> = const { Cell::new(false) };
}

fn user_id() -> Option<i64> {
    store::stored_user().map(|u| u.id)
}

fn key(user: i64) -> String {
    format!("log:{user}")
}

async fn load(user: i64) -> Log {
    if let Some(log) = LOG.with_borrow(|l| l.as_ref().filter(|(u, _)| *u == user).map(|(_, log)| log.clone())) {
        return log;
    }
    let log = match kv_get(&key(user)).await {
        Ok(v) => v
            .as_string()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        Err(_) => Log::default(),
    };
    LOG.with_borrow_mut(|l| *l = Some((user, log.clone())));
    log
}

/// Change the log in memory and save it. Edits are synchronous, so two
/// tasks can't interleave inside one.
async fn update(user: i64, f: impl FnOnce(&mut Log)) {
    load(user).await;
    let json = LOG.with_borrow_mut(|l| {
        let (_, log) = l.as_mut().filter(|(u, _)| *u == user)?;
        f(log);
        serde_json::to_string(log).ok()
    });
    if let Some(json) = json {
        let _ = kv_set(&key(user), &json).await;
    }
}

/// Add events to the log, ignoring IDs it already has.
fn merge(log: &mut Log, events: Vec<Event>) {
    let mut seen: HashSet<String> = log.events.iter().map(|e| e.id.clone()).collect();
    for ev in events {
        if seen.insert(ev.id.clone()) {
            log.events.push(ev);
        }
    }
}

/// Save a new event on this device and send it when possible.
pub async fn record(ev: Event) {
    let Some(user) = user_id() else { return };
    update(user, |log| {
        log.outbox.push(ev.id.clone());
        merge(log, vec![ev]);
    })
    .await;
    let _ = sync().await;
}

/// Send the outbox, then fetch what other devices added.
pub async fn sync() -> Result<(), String> {
    let Some(user) = user_id() else {
        return Err("Not logged in.".into());
    };
    if SYNCING.replace(true) {
        return Ok(());
    }
    let result = sync_once(user).await;
    SYNCING.set(false);
    result
}

async fn sync_once(user: i64) -> Result<(), String> {
    let log = load(user).await;
    if !log.outbox.is_empty() {
        let pending: HashSet<&String> = log.outbox.iter().collect();
        let out: Vec<Event> = log.events.iter().filter(|e| pending.contains(&e.id)).cloned().collect();
        let sent: HashSet<String> = out.iter().map(|e| e.id.clone()).collect();
        for chunk in out.chunks(500) {
            api::post::<_, EventsResp>("/api/events", chunk).await?;
        }
        update(user, |log| log.outbox.retain(|id| !sent.contains(id))).await;
    }
    let resp: SyncResp = api::get(&format!("/api/sync?since={}", log.cursor)).await?;
    update(user, |log| {
        log.cursor = log.cursor.max(resp.cursor);
        merge(log, resp.events);
    })
    .await;
    Ok(())
}

/// The learner's progress from the local log, after syncing if the server
/// can be reached. Fails only when this device has never synced.
pub async fn progress() -> Result<Progress, String> {
    let Some(user) = user_id() else {
        return Err("Please log in again.".into());
    };
    let synced = sync().await;
    let log = load(user).await;
    if let Err(e) = synced
        && log.cursor == 0
        && log.events.is_empty()
    {
        return Err(e);
    }
    Ok(progress::compute(&log.events, util::now_ms(), util::tz_offset_min()))
}

/// How many results in the loaded log are waiting to be sent.
pub fn pending() -> usize {
    LOG.with_borrow(|l| l.as_ref().map_or(0, |(_, log)| log.outbox.len()))
}

/// Drop cached lessons and courses (they're assembled per learner).
pub fn clear_caches() {
    spawn_local(async {
        let _ = kv_clear_caches().await;
    });
}

/// Forget everything stored on this device (on logout).
pub fn clear() {
    LOG.with_borrow_mut(|l| *l = None);
    spawn_local(async {
        let _ = kv_clear().await;
    });
}
