// Lingo service worker: keeps the app, ready lessons and their audio on the
// device so lessons work offline. Progress itself lives in IndexedDB (see
// src/sync.rs); this only caches GET responses. Where no service worker runs
// (the Android app), src/offline.rs does the same from the page, in the same
// caches, so keep the cache names and rules here and there in step.
//
//   pages            network first, falling back to the cached app shell
//   /api/audio/*     cache first (audio files never change)
//   lesson, story, practice and course API calls
//                    network first, falling back to the last copy
//   other files      cached copy at once, refreshed in the background

const SHELL = "lingo-shell-v2";
const STATIC = "lingo-static-v1";
const API = "lingo-api-v1";
const AUDIO = "lingo-audio-v1";
const KEEP = [SHELL, STATIC, API, AUDIO];
const CACHED_API = /^\/api\/(courses?|lesson|story|practice)(\/|$)/;
// The server sends Vary: Origin (CORS), and the release build loads its
// files with crossorigin, so a cached copy must match whatever the headers.
const MATCH = { ignoreVary: true };

self.addEventListener("install", (event) => {
  event.waitUntil(precache().catch(() => {}));
  self.skipWaiting();
});

/// Store the app shell and the files it loads.
async function precache() {
  const resp = await fetch("/", { cache: "no-store" });
  if (!resp.ok) return;
  const html = await resp.clone().text();
  await (await caches.open(SHELL)).put("/", resp);
  const files = new Set();
  for (const m of html.matchAll(/(?:href|src)=["'](\/[^"']+)["']/g)) files.add(m[1]);
  // wasm-bindgen loads its own files from the module script.
  for (const m of html.matchAll(/["'](\/[^"']+\.(?:wasm|js))["']/g)) files.add(m[1]);
  const cache = await caches.open(STATIC);
  await Promise.all([...files].map((f) => cache.add(f).catch(() => {})));
}

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.filter((k) => !KEEP.includes(k)).map((k) => caches.delete(k))))
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;
  if (req.mode === "navigate") {
    event.respondWith(page(req));
  } else if (url.pathname.startsWith("/api/audio/")) {
    event.respondWith(cacheFirst(AUDIO, req));
  } else if (CACHED_API.test(url.pathname)) {
    event.respondWith(networkFirst(req, url));
  } else if (!url.pathname.startsWith("/api/") && url.pathname !== "/sw.js") {
    event.respondWith(staleWhileRevalidate(req));
  }
});

async function page(req) {
  try {
    const resp = await fetch(req);
    if (resp.ok && resp.headers.get("content-type")?.includes("text/html")) {
      const html = await resp.clone().text();
      const cache = await caches.open(SHELL);
      await cache.put("/", resp.clone());
      pruneStatic(html);
    }
    return resp;
  } catch (e) {
    const shell = await caches.match("/", { cacheName: SHELL, ...MATCH });
    if (shell) return shell;
    throw e;
  }
}

/// Drop built files (their names carry a content hash) that the current
/// page no longer uses.
async function pruneStatic(html) {
  const cache = await caches.open(STATIC);
  for (const req of await cache.keys()) {
    const path = new URL(req.url).pathname;
    const built = /-[0-9a-f]{16}(_bg)?\.(js|wasm|css)$/.test(path) || path.startsWith("/snippets/");
    if (built && !html.includes(path.slice(1))) {
      await cache.delete(req);
    }
  }
}

async function cacheFirst(name, req) {
  const cache = await caches.open(name);
  const hit = await cache.match(req, MATCH);
  if (hit) return hit;
  const resp = await fetch(req);
  if (resp.status === 200) await cache.put(req, resp.clone());
  return resp;
}

async function staleWhileRevalidate(req) {
  const cache = await caches.open(STATIC);
  const hit = await cache.match(req, MATCH);
  const fresh = fetch(req)
    .then((resp) => {
      if (resp.status === 200) cache.put(req, resp.clone());
      return resp;
    })
    .catch(() => undefined);
  return hit || (await fresh) || Response.error();
}

/// A response worth keeping: lessons and stories only once they're ready.
async function keepable(url, resp) {
  if (resp.status !== 200) return false;
  if (!/^\/api\/(lesson|story)\//.test(url.pathname)) return true;
  try {
    return (await resp.clone().json()).status === "ready";
  } catch (_) {
    return false;
  }
}

async function networkFirst(req, url) {
  // ?retry=true asks the server to try again; it's the same content.
  const key = new URL(url);
  key.searchParams.delete("retry");
  const cache = await caches.open(API);
  try {
    const resp = await fetch(req);
    if (await keepable(url, resp)) await cache.put(key.href, resp.clone());
    return resp;
  } catch (e) {
    const hit = await cache.match(key.href, MATCH);
    if (hit) return hit;
    throw e;
  }
}
