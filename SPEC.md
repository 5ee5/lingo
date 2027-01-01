# Lingo — Specification

Status: M1–M4 are built and in use (§11). Last updated 2026-12-18.

A language-learning app that keeps the *learning* mechanics of Duolingo-style apps and drops
everything else. Original name, look and branding — no copying of Duolingo's name, mascot, art
or visual style.

---

## 1. Scope

### Languages
- Base (UI + instructions) language: **English**.
- Target languages: **Latin American Spanish** (`es`, ustedes only, no vosotros, LatAm vocabulary)
  and **France French** (`fr`).
- Levels: **A1 → B1** in v1. B2 later, added as new outline files only (no code changes).

### In scope (learning)
- Course path: CEFR level → unit → lessons, in a fixed order.
- Exercise types: translate (typing, both directions), word bank (tap to build), match pairs,
  pick the correct option, fill in the blank, listen & type, listen & repeat (speaking).
- Spaced-repetition review (FSRS) and a mistakes practice mode.
- One **Story** per unit (short dialogue + comprehension questions).
- **Skip tests** to jump ahead.

### In scope (light gamification)
- XP, daily XP goal, streak, streak freezes, personal stats. Details in §5.

### Out of scope
Hearts/energy, gems, shop, leagues/leaderboards, quests, badges/achievements, chests, XP boosts,
friends/social, ads, subscriptions, guilt-trip notifications, podcasts, AI video call/roleplay,
non-language courses, certification tests. Notifications come later (§11).

---

## 2. Architecture

```
          ┌───────────────────────────────┐        ┌────────────────────────────┐
Browser ─▶│ app (Leptos CSR → WASM)       │        │ server (axum, Docker)      │
          │  uses `core`                  │◀──────▶│  uses `core`               │
Android ─▶│ same app bundled in Tauri 2   │ HTTPS  │  SQLite, Claude client,    │
          │  APK (assets inside the APK)  │ Bearer │  Piper TTS, audio store    │
          └───────────────────────────────┘        └────────────────────────────┘
                 IndexedDB: event log,                 lingo.<your-domain>
                 cached lessons + audio                 → Cloudflare tunnel
                                                        → 127.0.0.1:3300
```

### Cargo workspace
| Crate | Contents |
|---|---|
| `core` | Shared types, course-outline and lesson formats, FSRS (via the `fsrs` crate), answer matching, XP/streak rules, event log and its reducers. Compiled into both the WASM app and the server, so grading and scheduling behave the same on both. |
| `app` | Leptos client-side-rendered UI, built with Trunk. Talks to the server over HTTP; stores state in IndexedDB. |
| `src-tauri` | Tauri 2 wrapper that produces the Android APK, with the `app` build bundled inside it. |
| `server` | axum HTTP API, SQLite, auth, sync, lesson generation (Claude), answer disputes, Piper TTS, admin API, backups. |
| `outline` | Course outline data files plus a CLI that drafts them with the LLM for review. |

### Client storage
- IndexedDB (works in browsers and in Tauri's Android WebView): the user's event log, cached
  lessons with their audio, the session token.
- Logging out clears that user's local data.

---

## 3. Course content

### 3.1 Course outline (fixed, authored ahead of time)
- Path: `outline/<lang>/<level>/unit-NN.json` (or similar), committed to the repo and editable by hand.
- Per unit: title, topic, grammar points, target vocabulary. Each word/lemma has a **stable ID**
  (e.g. `es.comer`) used by FSRS and progress tracking.
- Size target: about 40 units and about 2,500 words per language for A1–B1.
- Drafted once with Claude through the `outline` CLI, then reviewed and edited by hand.

### 3.2 Lessons (generated at runtime, shared by everyone)
- **Model:** Claude Opus 5.5 (`claude-opus-5-5`), configurable. Calls go over raw HTTP with `reqwest`,
  because there is no official Rust SDK, and use structured outputs (`output_config.format`, a
  JSON schema of the lesson format). The API key comes from the `ANTHROPIC_API_KEY` environment
  variable on the server and never leaves it. Check for `stop_reason: "refusal"` and enable the
  server-side fallback (`fallbacks: "default"`).
- **Lesson shape:** 12–15 exercises, about 5 minutes. About 70% new material (the unit's words and
  grammar) and about 30% review of the user's due FSRS items.
- **Sharing:** the new-material part is generated once per `(language, unit, lesson index)` and
  stored for all users. Review exercises come from a shared **per-word exercise pool**; the LLM
  is only called when a word has no unused exercise left. Each user's lesson is assembled from
  these pieces according to their own FSRS state.
- **Each exercise carries:** prompt, type, target word IDs, **a list of accepted answers**,
  distractors where relevant, and a reference to its audio.
- **Validation before storing:** the output must match the schema, every exercise must have at
  least one accepted answer, the unit's target words must appear, and there must be no English
  where the target language is expected. On failure, regenerate automatically, up to 2 retries.
- **Latency:** generation runs as a background job on the server. Clients keep the **next 3
  lessons plus a review set** downloaded ahead of time. The "Preparing your lesson…" screen only
  appears when a lesson has never been generated and the download-ahead hasn't caught up.
- **One set per lesson:** the server saves a job's exercises and marks the lesson ready in one
  transaction, replacing anything the lesson had before. Regenerating a lesson that is already
  being generated discards the old exercises and waits for the running job instead of paying for
  a second one. Jobs cut off by a restart are cleared when the server starts, and only then.
- **Failed jobs:** a job that fails or crashes marks its lesson as failed, and the learner can retry.
  A client that disconnects while asking for a lesson doesn't stop or block its generation.
- **Stories:** one per unit, generated the same way and shared. A story is a dialogue using the
  unit's words, followed by comprehension questions.

### 3.3 Audio
- Made by **Piper** text-to-speech on the server: a LatAm Spanish voice (`es_MX`) and a French
  voice (`fr_FR`). The exact voices are chosen in M1.
- Generated together with each lesson, stored as small files, and downloaded with the lesson so
  it works offline.

### 3.4 Content quality loop
- Every exercise has a **"Report a problem"** button with the reasons wrong translation,
  unnatural sentence, broken audio, or other.
- A reported exercise is hidden for the reporter immediately.
- In the admin page: fix it, delete it, or regenerate it. The change applies to everyone.

---

## 4. Answer checking

1. Check the typed answer **on the device** against the accepted-answer list.
2. Leniency: an answer that is only wrong in **accents, punctuation or capitalisation** counts as
   **correct, with a note** (for example "Watch the accent: *está*" or "Watch the punctuation: ¿…?").
3. Accent buttons appear under the input for the current language (es: á é í ó ú ñ ü ¿ ¡;
   fr: é è ê ë à â î ï ô û ù ü ç œ).
4. If an answer is marked wrong, the user can press **"My answer was right"**. The server asks
   the LLM, and if it agrees, the attempt is re-scored as correct and the answer counts for that
   user from then on. It joins the exercise's accepted list for everyone only once an admin
   approves it; if the admin rejects it, it stops counting for the user too. The answer is given
   to the LLM marked as untrusted data, to be judged and never followed.

Speaking: **listen and repeat**. The user records themselves saying the sentence. The server
transcribes the recording with Whisper (whisper.cpp, large-v3-turbo, on the GPU) and lines the
transcript up with the sentence word by word, ignoring accents, punctuation and capitals and
forgiving a letter or two in longer words. At least 80% of the words heard counts as correct;
the words that weren't heard are marked. Recordings aren't kept.

Can't listen or speak: listen & type has **"Can't listen now"** and listen & repeat has
**"Can't speak now"**. Either turns that kind off on the device for an hour (or for good from the
profile page), and while it's off those exercises are shown as a word bank that builds the
sentence's English translation, scored like any other. Each listening exercise is generated with
its English translations and distractor words for this; ones generated before that get them in
the background when the server starts. An exercise without a translation is skipped instead and
isn't scored.

---

## 5. Gamification rules

### XP
| Activity | XP |
|---|---|
| New lesson completed | 20 |
| Combo bonus | +1 per 3 consecutive correct answers (longest run in the lesson), max +5 |
| Repeating a completed lesson | 5 |
| Practice session (mistakes or word review) | 10 |
| Story | 20 (5 when repeated) |
| Skip test passed | 50 |

There is no perfect-lesson bonus and no XP multipliers.

### Daily goal and streak
- Daily XP goal: 10 / 20 / 30 / 50, chosen by the user. It is tracked separately and **does not**
  affect the streak.
- **The streak counts a day once the first lesson of that day is completed.** Days use the
  user's local midnight.
- Streak freeze: one is earned every 7 streak days, at most 2 are held, and they're used
  automatically on a missed day. They can't be bought, because there is no currency. For two
  days after a freeze is used, the home screen says which missed day it covered.

### Stats (profile)
Total XP, a 7-day XP chart, and personal bests (most XP in a day, longest streak). These are
shown as stats, not badges.

---

## 6. Skipping ahead

- Every unit beyond the current one has a **Skip to here** button.
- The test covers all units between the current unit and the chosen one: about **4 questions per
  skipped unit, capped at 30**.
- **Pass mark ≥ 80%:** the units in between are marked complete and +50 XP is awarded. Their
  words go into FSRS as "known", so they come up for review soon and settle naturally.
- **Fail:** no penalty. The user can retry immediately, and each attempt generates a new test.

---

## 7. Progress, sync and FSRS

- All progress is an **append-only event log**, for example `LessonCompleted`, `ExerciseAnswered`,
  `ItemReviewed{rating}`, `SkipTestPassed`, `FreezeEarned`, `FreezeUsed`, `GoalChanged`.
- XP, streak, freezes, unit completion and the FSRS card state are **always recomputed from the
  log** by reducers in `core`.
- Sync: the client and server exchange events they haven't seen yet (union merge by event ID), so
  two devices can never conflict.
- Works fully offline using cached lessons. Events queue up locally and sync when back online.

---

## 8. Accounts and security

- **Invite-only registration.** The admin creates and revokes invite codes, and registering
  requires a valid code.
- Email + password, hashed with **Argon2id**. There is no email verification and no password-reset
  email; the admin resets passwords from the admin page or the CLI.
- **Failed logins and registrations are limited** per client address (30) and per account (10),
  refilling over 15 minutes (configurable); past that the server answers 429. An account that
  doesn't exist is limited the same way. So that nobody can lock an account's owner out by
  guessing at it, each address the owner used in the last 90 days has a limit of its own for that
  account. Those addresses are stored hashed.
- The client's address is taken from Cloudflare's header only when the connection comes from a
  trusted proxy.
- An invite is checked before the password is hashed, and hashing never runs on the threads that
  serve requests.
- On login the server issues a random **session token**. It is stored hashed in SQLite, sent as an
  `Authorization: Bearer` header by both the web app and the Android app, lasts 90 days and
  renews while in use. Logging out revokes it.
- The first login on a device needs a connection. After that the app works offline with the
  stored token.
- Each user can have 30 disputed answers and 200 recordings checked per UTC day (configurable);
  past that the server answers 429. There are no other spending caps at first. **Every LLM call
  is logged** with its user, purpose, model, tokens and estimated cost.

### Admin page (admin account only) and matching server CLI
- Create and revoke invite codes
- Reset passwords
- LLM cost per user and per day
- Queue of reported exercises: fix, delete or regenerate
- Queue of disputed answers the LLM agreed with: approve for everyone or reject

---

## 9. Look and feel

- An original design, built for phones first, with clean and minimal styling.
- Light and dark themes, one accent colour, no mascot, large tap targets.
- End-of-lesson screen: XP earned (including the combo), accuracy, and the streak.

---

## 10. Deployment and operations

- Runs on this machine (28-core Xeon, 62 GB RAM, GTX 1070) as a **Docker Compose** service.
  Piper is inside the image; SQLite and the audio files live on a volume.
- The port is bound to **`127.0.0.1:3300`** only. The existing Cloudflare tunnel gets a new ingress
  rule `lingo.<your-domain> → http://localhost:3300` in its cloudflared config.
- The server also serves the web app's static files.
- **Backups:** a nightly SQLite `VACUUM INTO` snapshot to the host folder in **`LINGO_BACKUP_HOST_DIR`** (a separate
  physical disk), keeping 14 days. Audio is not backed up because it can be regenerated. An
  off-site copy (rclone → R2/B2) is a later improvement.
- **Android:** install a JDK and the Android SDK and NDK on this machine, build a release APK
  signed with your own key, and sideload it. There is no Play Store release.

---

## 11. Milestones

| # | Status | Deliverable |
|---|---|---|
| **M1** | Done | `core` + `server` + web `app`. Spanish only, A1 outline, runtime lesson generation with validation, Piper audio, answer checking with disputes, XP/streak/goal, invite-only accounts, admin page, Docker + tunnel + backups. Proves that runtime-generated lessons are actually good. |
| **M2** | Done | French. The full A1–B1 outline for both languages, Stories, skip tests, practice/mistakes mode, offline download-ahead cache, event-log sync. |
| **M3** | Done | Android APK via Tauri 2 (bundled assets, sideloaded). Optional plain daily reminder via the Tauri notification plugin. |
| **M4** | Done | Speaking exercises scored with Whisper on the server (GPU), by fuzzy-matching the transcript to the target sentence. |

Later ideas: B2 content, an off-site backup copy, per-user cost caps if needed, paste-your-own
texts into exercises, an optional "more practice" mode of freshly generated content.

---

## 12. Known risks

- **Leptos + Tauri 2 on Android:** Tauri's official Leptos guide targets Leptos 0.6, and there is no
  recent Android write-up for 0.7/0.8, so expect some trial and error in M3.
- **Android WebView** has no Web Speech API at all. That is why audio comes from the server
  (Piper) and speaking scoring from the server (Whisper), not from the device.
- **Generation quality** is the main product risk. It is mitigated by the fixed outline,
  validation, the shared cache, reports and admin fixes. M1 exists to test it early.
- **Generation latency** (about 30–60 s per lesson with Opus) is mitigated by background
  generation and downloading 3 lessons ahead.
