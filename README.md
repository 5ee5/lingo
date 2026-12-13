<img src="app/icons/logo.svg" alt="Lingo" height="64">

# Lingo

A personal language-learning app: English → Latin American Spanish and the French of France,
CEFR A1 to B1. The agreed design is in [SPEC.md](SPEC.md). Milestones **M1** and **M2** are
done: both full courses on the web with practice, skip tests, stories and offline use.
**M3**, the Android app, is in progress.

## Layout

| Path | What |
|---|---|
| `core/` | `lingo-core`: shared types, answer matching, XP/streak rules, FSRS, API contract (`core/src/api.rs`) |
| `server/` | `lingo-server`: axum API, SQLite, Claude lesson generation, Piper audio, admin, backups |
| `app/` | `lingo-app`: Leptos web app (Trunk) |
| `outline/<lang>/<level>/` | Course outlines: Spanish and French, A1–B1, 40 units and about 2,350 words each |

## Run with Docker (production)

```bash
cp .env.example .env        # then put your ANTHROPIC_API_KEY in .env
docker compose up -d --build
```

The app listens on `127.0.0.1:3300`, plus a second address if you set `LINGO_LAN_BIND` in `.env`
(for example your server's LAN address). Data (SQLite + audio) lives in `./data`, and nightly
backups (03:30 UTC, 14 days kept) go to `LINGO_BACKUP_HOST_DIR` (default `./backups`).

**The first account you register becomes the admin and doesn't need an invite.** Every later
account needs an invite code from the admin page.

### Automatic deploys

Every push to `main` that passes CI is deployed by
[`.github/workflows/deploy.yml`](.github/workflows/deploy.yml), on a self-hosted GitHub Actions
runner on the production host. Production runs from a checkout of its own, separate from any
working copy, with its `.env` (including `COMPOSE_PROJECT_NAME=lingo-prod`) and `data/` next to it.
Each deploy:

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

## Run for development

```bash
cargo run -p lingo-server                 # API on 127.0.0.1:3300 (reads ANTHROPIC_API_KEY, PIPER_* from env)
```

```bash
cd app && trunk serve                     # web app with /api proxied to the server
```

Without `PIPER_VOICE_ES` and a `piper` binary on PATH, lessons are generated without audio and
the listening exercises are skipped.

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
| `LINGO_PREFETCH` | `3` lessons generated ahead |
| `LINGO_MAX_GENERATIONS` | `3` concurrent generations |
| `LINGO_BIND` | `127.0.0.1:3300` (`0.0.0.0:3300` in Docker) |
| `LINGO_DATA_DIR`, `LINGO_OUTLINE_DIR`, `LINGO_STATIC_DIR` | `data`, `outline`, `app/dist` |
| `LINGO_BACKUP_DIR`, `LINGO_BACKUP_KEEP_DAYS` | unset (no backups), `14` |
| `PIPER_BIN`, `PIPER_VOICE_ES`, `PIPER_VOICE_FR`, `FFMPEG_BIN` | `piper`, unset, unset, `ffmpeg` |
| `LINGO_LAN_BIND` (Compose only) | unset: also publish on this `address:port` |
| `LINGO_BACKUP_HOST_DIR` (Compose only) | `./backups`: host folder mounted as `/backups` |

## Tests

```bash
cargo test
```
