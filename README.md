<img src="app/icons/logo.svg" alt="Lingo" height="64">

# Lingo

A personal language-learning app: English → Latin American Spanish and the French of France,
CEFR A1 to B1. The agreed design is in [SPEC.md](SPEC.md). Milestones **M1** to **M4** are
done: both full courses on the web and Android with practice, skip tests, stories and offline
use, and speaking exercises scored with Whisper. Anything left unfinished is listed in
[PROGRESS.md](PROGRESS.md).

## Layout

| Path | What |
|---|---|
| `core/` | `lingo-core`: shared types, answer matching, XP/streak rules, FSRS, API contract (`core/src/api.rs`) |
| `server/` | `lingo-server`: axum API, SQLite, Claude lesson generation, Piper audio, admin, backups |
| `app/` | `lingo-app`: Leptos web app (Trunk) |
| `src-tauri/` | `lingo-android`: the Android app, Tauri 2 around the web app (a separate Cargo workspace) |
| `whisper/` | Image for the speech recogniser (whisper.cpp on an NVIDIA GPU) that scores speaking |
| `outline/<lang>/<level>/` | Course outlines: Spanish and French, A1–B1, 40 units and about 2,350 words each |

## Run with Docker (production)

```bash
cp .env.example .env        # then put your ANTHROPIC_API_KEY in .env
docker compose up -d --build
```

The app listens on `127.0.0.1:3300`. To publish it on a second address too (for example your
server's LAN address), set `COMPOSE_FILE=compose.yaml:compose.lan.yaml` and
`LINGO_LAN_BIND=192.168.1.10:3300` in `.env`. Data (SQLite + audio) lives in `./data`, and nightly
backups (03:30 UTC, 14 days kept) go to `LINGO_BACKUP_HOST_DIR` (default `./backups`).

Compose also builds and runs `whisper`, the speech recogniser for speaking exercises. It needs
an NVIDIA GPU with the [NVIDIA Container
Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html),
and its first build takes a while (CUDA plus a 900 MB model). The image targets GTX 10-series
cards; for another card set `WHISPER_CUDA_ARCH` in `.env` to its [compute
capability](https://developer.nvidia.com/cuda-gpus) without the dot (an RTX 3060 is `86`). On a
machine without a GPU, run `docker compose up -d --build lingo` to leave it out: speaking
exercises then can't be checked, and learners press **Can't speak now** to do them as a word
bank instead.

The log (`docker compose logs -f lingo`) has a line for each API call and page load, with its
status, time taken and the visitor's address (from Cloudflare when the tunnel is used; see
[Login limits](#login-limits-and-trusted-proxies)). Set
`RUST_LOG=lingo_server=debug` in `.env` to see audio and other file downloads too.

**The first account you register becomes the admin and doesn't need an invite.** Every later
account needs an invite code from the admin page.

The admin page also resets passwords, shows what Claude has cost per user and per day, and has
two queues to work through:

- **Reports**: exercises a learner reported. Fix, delete or regenerate them.
- **Disputes**: answers that were marked wrong, that the learner disputed and Claude then
  accepted. Such an answer counts only for that learner until you approve it for everyone; if
  you reject it, it stops counting for them too.

### Login limits and trusted proxies

Failed logins and registrations are limited to 30 per client address and 10 per account. Both
refill steadily over 15 minutes, past them the server answers 429 with how long to wait, and
successful ones don't count. An address the owner of an account has used in the last 90 days has
a limit for that account of its own, so others guessing at the account can't lock its owner out
there. On an address that is new to the account, the owner may have to wait while someone is
guessing. Nobody who is already logged in is affected. Restarting the server clears the limits.

The client's address comes from Cloudflare's `CF-Connecting-IP` header, but only on connections
from a proxy in `LINGO_TRUSTED_PROXIES`, since anyone else could write what they like there. It
is a comma-separated list of addresses and networks (`10.0.0.0/8`), and the word `gateway` means
the default gateway. In the Docker image it is `127.0.0.1,::1,gateway`, which suits `cloudflared`
running on the Docker host: its connections reach the container from the Docker network's
gateway. If `cloudflared` runs elsewhere, set it to that address; until then all its visitors
share one limit, and the log warns `ignoring CF-Connecting-IP from …`.

### Automatic deploys

Every push to `main` that passes CI is deployed by
[`.github/workflows/deploy.yml`](.github/workflows/deploy.yml), on a self-hosted GitHub Actions
runner on the production host. Production runs from a checkout of its own, separate from any
working copy, with its `.env` (including `COMPOSE_PROJECT_NAME=lingo-prod`) and `data/` next to it.
Don't edit, build or switch branches in that checkout: every deploy resets it, and uses the
commit it is on to decide what to skip and what to roll back to. Each deploy:

1. checks the commit is on `main` (and skips one older than what is running),
2. takes a backup,
3. resets the checkout to the commit and runs `docker compose up -d --build`,
4. waits for the web app and API to answer, and rolls back to the previous commit if they don't.

A deploy can also be started by hand from the Actions tab (**Deploy → Run workflow**).

Setting up the runner (once, on the production host):

1. Clone the repository into the production folder and put `.env` and `data/` there.
2. Download the runner from **Settings → Actions → Runners → New self-hosted runner**, then
   configure it with the label `lingo-prod` (`./config.sh … --labels lingo-prod`).
3. Add `LINGO_PROD_DIR=<path to the production folder>` to the runner's own `.env` file; the
   path stays off GitHub.
4. Install it as a service: `sudo ./svc.sh install $USER && sudo ./svc.sh start`.

Because the repository is public, **Settings → Actions → General** must require approval for
workflows from all outside contributors, so pull requests from forks can't run code on the
runner. Only approve a fork's workflow run after reading its changes.

### Updating the workflows' actions

Every action in `.github/workflows/` is pinned to a full commit SHA, with its version in a
comment, so that a moved tag can't change what runs next to the Android signing key. To update
one, look up the new version's commit and change both (for a tag listed twice, use the `^{}`
line):

```bash
git ls-remote https://github.com/actions/checkout 'refs/tags/v7*'
```

`dtolnay/rust-toolchain` has no releases: use a commit on its `master` branch, which needs
`toolchain: stable` spelt out.

## Run for development

```bash
cargo run -p lingo-server                 # API on 127.0.0.1:3300 (reads ANTHROPIC_API_KEY, PIPER_* from env)
```

```bash
cd app && trunk serve                     # web app with /api proxied to the server
```

Without `PIPER_VOICE_ES` and a `piper` binary on PATH, lessons are generated without audio and
the listening exercises are skipped. To check speaking exercises, run the speech recogniser
and point the server at it:

```bash
docker build -t lingo-whisper whisper
docker run --rm --gpus all -p 127.0.0.1:8080:8080 lingo-whisper
LINGO_WHISPER_URL=http://127.0.0.1:8080 cargo run -p lingo-server
```

## Android app

`src-tauri/` wraps the web app in [Tauri 2](https://v2.tauri.app) to make an APK for
sideloading. The APK carries its own copy of the app's files and calls the server at the
address given at build time in `LINGO_SERVER`. Lessons, stories and audio are kept for offline
use as on the web, but by the page itself (`app/src/offline.rs`), since the app has no service
worker. The profile page offers a daily reminder, skipped on days the goal is already met.

`src-tauri/` is a Cargo workspace of its own, so the server, CI and Docker never build Tauri.

### Tools (once)

- Rust targets: `rustup target add aarch64-linux-android x86_64-linux-android`
- Tauri CLI: `cargo install tauri-cli --version '^2' --locked`
- A JDK (17 or later) and the Android SDK with the NDK, for example under `~/Android`:

  ```bash
  export JAVA_HOME=~/Android/jdk ANDROID_HOME=~/Android/sdk
  export NDK_HOME=$(ls -d ~/Android/sdk/ndk/* | tail -1)
  ```

### Signing key (once)

Android only installs an update over an existing install if both are signed with the same key,
so keep this key and its password safe (and backed up): without it, the next version can only
be installed after uninstalling the old one, which drops its offline copies and any results not
yet synced.

```bash
mkdir -p ~/Android/keys && cd ~/Android/keys
keytool -genkeypair -v -keystore lingo-release.jks -alias lingo -keyalg RSA -keysize 4096 -validity 36500
```

Then create `src-tauri/gen/android/keystore.properties` (ignored by git):

```properties
storeFile=/home/you/Android/keys/lingo-release.jks
password=…
keyAlias=lingo
```

### Build and install

```bash
cd src-tauri
LINGO_SERVER=https://lingo.example.com cargo tauri android build --apk --target aarch64
```

The signed APK is
`src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk`.
Install it with `adb install -r <apk>`, or copy it to the phone and open it there (Android asks
once to allow installs from that app).

Bump `version` in `src-tauri/tauri.conf.json` for each release you hand out: Android uses it
for the version code and won't install an older one over a newer one.

### Releases

When a push to main passes CI and carries an app version that has no release yet, the Release
workflow (`.github/workflows/release.yml`) builds the signed APK on GitHub and publishes it as
release `v<version>` with `lingo-<version>.apk` attached. So releasing is: bump the version,
merge, push. Learners download the APK from the repository's Releases page on their phone.

APKs built by this workflow get the repository's name in `LINGO_REPO`. When the home page opens (at most
twice a day) they ask GitHub for the latest release, and when it's newer than the installed
version the home page offers to download it (`app/src/update.rs`). An APK built without
`LINGO_REPO`, and the web app, never check.

It needs these repository settings (Settings → Secrets and variables → Actions):

| Name | Kind | Value |
|---|---|---|
| `ANDROID_KEYSTORE_BASE64` | secret | `base64 -w0 lingo-release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | secret | the keystore's password |
| `ANDROID_KEY_ALIAS` | secret | `lingo` |
| `LINGO_SERVER` | variable | the server address built into the app |

Releases are public, and the server address can be read from the APK; accounts still need an
invite.

The app is a snapshot of the web app, while the server updates itself on every push, so keep
API changes backward compatible (add fields, don't rename or remove them) until everyone has
the new APK.

For a debug build to try on an emulator, add `--debug --target x86_64` and point
`LINGO_SERVER` at `http://10.0.2.2:3300` (the emulator's name for this machine).

## Server commands

```bash
docker compose exec lingo lingo-server create-invite
```

```bash
docker compose exec lingo lingo-server reset-password user@example.com 'new-password'
```

```bash
docker compose exec lingo lingo-server backup
```

Others: `make-admin EMAIL`, `check-outline`.

All of them are safe to run while the server is up. Lessons that were being generated when the
server stopped are cleared, to be generated again, only when the server itself starts.

### Checking for damaged lessons

Before the fix of January 2027, a lesson could lose its `lessons` row while it was being
generated, and then be generated and stored a second time.
[`server/sql/find-damaged-lessons.sql`](server/sql/find-damaged-lessons.sql) lists the lessons
this happened to. It only reads; run it on a backup rather than the live database:

```bash
sqlite3 -readonly -box <backup folder>/lingo-YYYY-MM-DD.db < server/sql/find-damaged-lessons.sql
```

### Drafting a course outline

Outlines are drafted one level at a time with Claude, then reviewed and edited by hand.
The command continues from the levels already in `outline/<lang>/`, never repeats a word
the course already teaches, and writes `outline/<lang>/<level>/unit-NN.json`:

```bash
cargo run -p lingo-server -- draft-outline fr a2 14 60   # LANG LEVEL UNITS WORDS_PER_UNIT
```

`WORDS_PER_UNIT` must be a multiple of 6 (one lesson teaches 6 words). Run
`check-outline` afterwards; the server refuses to start on an invalid outline.

## Configuration (environment)

| Variable | Default |
|---|---|
| `ANTHROPIC_API_KEY` | (required for lesson generation) |
| `LINGO_MODEL` | `claude-opus-5-5` |
| `LINGO_LESSON_EFFORT` / `LINGO_DISPUTE_EFFORT` | `medium` / `low` |
| `LINGO_DISPUTE_DAILY_LIMIT` | `30` disputed answers checked per user and UTC day (`0`: no limit) |
| `LINGO_SPEAK_DAILY_LIMIT` | `200` recordings checked per user and UTC day (`0`: no limit) |
| `LINGO_AUTH_ADDRESS_LIMIT` | `30` failed logins and registrations per client address (`0`: no limit) |
| `LINGO_AUTH_ACCOUNT_LIMIT` | `10` failed logins, and as many registrations, per account (`0`: no limit) |
| `LINGO_TRUSTED_PROXIES` | `127.0.0.1,::1` (and `gateway` in Docker): proxies whose `CF-Connecting-IP` is believed |
| `LINGO_PREFETCH` | `3` lessons generated ahead |
| `LINGO_MAX_GENERATIONS` | `3` concurrent generations |
| `LINGO_BIND` | `127.0.0.1:3300` (`0.0.0.0:3300` in Docker) |
| `LINGO_DATA_DIR`, `LINGO_OUTLINE_DIR`, `LINGO_STATIC_DIR` | `data`, `outline`, `app/dist` |
| `LINGO_BACKUP_DIR`, `LINGO_BACKUP_KEEP_DAYS` | unset (no backups), `14` |
| `PIPER_BIN`, `PIPER_VOICE_ES`, `PIPER_VOICE_FR`, `FFMPEG_BIN` | `piper`, unset, unset, `ffmpeg` |
| `LINGO_WHISPER_URL` | unset: speaking isn't checked (Compose sets `http://whisper:8080`) |
| `WHISPER_CUDA_ARCH` (Compose only) | `61`: GPU compute capability the speech recogniser is built for |
| `COMPOSE_FILE` (Compose only) | unset; `compose.yaml:compose.lan.yaml` also publishes on `LINGO_LAN_BIND` |
| `LINGO_LAN_BIND` (Compose only) | unset: the second `address:port`, used by `compose.lan.yaml` |
| `LINGO_BACKUP_HOST_DIR` (Compose only) | `./backups`: host folder mounted as `/backups` |

## Tests

```bash
cargo test
```
