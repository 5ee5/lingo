//! Generation jobs from start to finish against a fake Claude, including
//! what happens when something interferes with a job while it runs.

use crate::content::{self, Job};
use crate::disputes::tests::state_with;
use crate::state::AppState;
use axum::Json;
use lingo_core::Lang;
use lingo_core::exercise::{Exercise, Kind};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::Semaphore;

const UNIT: &str = "es-a1-01";

/// A Claude that writes a valid lesson, test or story, but only once `gate`
/// has a permit for it.
struct Claude {
    calls: AtomicUsize,
    gate: Semaphore,
}

impl Claude {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn open(&self) {
        self.gate.add_permits(1000);
    }
}

fn reply(request: &Value, word_ids: &[String]) -> Value {
    let wanted = &request["output_config"]["format"]["schema"]["properties"];
    if wanted["exercises"].is_object() {
        let exercise = json!({
            "kind": "translate_to_target", "prompt": "Hello.", "audio_text": "Hola.", "answers": ["Hola."],
            "options": [], "distractors": [], "translations": [], "pairs": [], "word_ids": word_ids,
        });
        json!({"exercises": vec![exercise; 10]})
    } else {
        json!({
            "title": "Hola", "title_en": "Hello",
            "lines": vec![json!({"speaker": "Ana", "text": "¿Cómo estás?", "en": "How are you?"}); 8],
            "questions": vec![json!({"question": "Who?", "options": ["A", "B", "C"], "answer": "A"}); 4],
        })
    }
}

async fn setup() -> (AppState, Arc<Claude>) {
    let claude = Arc::new(Claude {
        calls: AtomicUsize::new(0),
        gate: Semaphore::new(0),
    });
    let courses = content::load_courses(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../outline")).unwrap();
    let words = &courses[&Lang::Es].unit(UNIT).unwrap().words;
    let word_ids: Vec<String> = words.iter().map(|w| w.id.clone()).collect();
    let fake = claude.clone();
    let router = axum::Router::new().route(
        "/v1/messages",
        axum::routing::post(move |Json(body): Json<Value>| async move {
            fake.calls.fetch_add(1, Ordering::SeqCst);
            fake.gate.acquire().await.unwrap().forget();
            Json(json!({
                "model": "claude-opus-5-5",
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 1, "output_tokens": 1},
                "content": [{"type": "text", "text": reply(&body, &word_ids).to_string()}],
            }))
        }),
    );
    let mut state = state_with(router).await;
    state.courses = Arc::new(courses);
    (state, claude)
}

/// One job of each kind, with the number of exercises the fake writes for it.
fn jobs() -> [(Job, i64); 3] {
    let unit_id = || UNIT.to_string();
    [
        (
            Job::Lesson {
                unit_id: unit_id(),
                index: 0,
            },
            10,
        ),
        (Job::UnitTest { unit_id: unit_id() }, 10),
        (Job::Story { unit_id: unit_id() }, 4),
    ]
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..1000 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting until {what}");
}

async fn request(state: &AppState, job: &Job) {
    content::request_generation(state, Lang::Es, job.clone(), Some(1), true)
        .await
        .unwrap();
}

/// Start `job` and wait until Claude has its request.
async fn start(state: &AppState, claude: &Claude, job: &Job) {
    let before = claude.calls();
    request(state, job).await;
    until("Claude is called", async || claude.calls() > before).await;
}

async fn no_job_running(state: &AppState) {
    until("no job is running", async || state.inflight.lock().unwrap().is_empty()).await;
}

async fn status(state: &AppState, key: &str) -> Option<String> {
    sqlx::query_scalar("SELECT status FROM lessons WHERE key = ?")
        .bind(key)
        .fetch_optional(&state.db)
        .await
        .unwrap()
}

/// How many exercises learners are served for `key`.
async fn live(state: &AppState, key: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM exercises WHERE lesson_key = ? AND deleted = 0")
        .bind(key)
        .fetch_one(&state.db)
        .await
        .unwrap()
}

/// An exercise left from an earlier generation of `key`.
async fn old_exercise(state: &AppState, key: &str) {
    let ex = Exercise {
        id: format!("old-{key}"),
        lang: Lang::Es,
        kind: Kind::TranslateToTarget,
        prompt: "Bye.".into(),
        audio_text: None,
        audio: None,
        answers: vec!["Adiós.".into()],
        options: vec![],
        pairs: vec![],
        word_ids: vec![],
        without_audio: None,
    };
    let mut conn = state.db.acquire().await.unwrap();
    content::insert_exercise(&mut conn, key, 0, &ex, 0).await.unwrap();
}

/// `backup`, `create-invite` and the other commands open the live database.
#[tokio::test]
async fn opening_the_database_leaves_running_generations_alone() {
    let (state, claude) = setup().await;
    for (job, exercises) in jobs() {
        let key = job.key();
        start(&state, &claude, &job).await;
        crate::db::connect(&state.cfg.db_path()).await.unwrap().close().await;
        assert_eq!(status(&state, &key).await.as_deref(), Some("generating"), "{key}");
        claude.gate.add_permits(1);
        no_job_running(&state).await;
        assert_eq!(status(&state, &key).await.as_deref(), Some("ready"), "{key}");
        assert_eq!(live(&state, &key).await, exercises, "{key}");
    }
}

#[tokio::test]
async fn starting_the_server_forgets_interrupted_generations() {
    let (state, _) = setup().await;
    for status in ["generating", "ready", "failed"] {
        sqlx::query("INSERT INTO lessons (key, lang, status, updated_at) VALUES (?, 'es', ?, 0)")
            .bind(status)
            .bind(status)
            .execute(&state.db)
            .await
            .unwrap();
    }
    crate::db::clear_interrupted_generations(&state.db).await.unwrap();
    assert_eq!(status(&state, "generating").await, None);
    assert!(status(&state, "ready").await.is_some());
    assert!(status(&state, "failed").await.is_some());
}

/// However a lesson's row got lost, what was paid for is kept, is the
/// lesson's only set of exercises, and isn't generated again.
#[tokio::test]
async fn exercises_are_never_stored_without_a_ready_lesson() {
    let (state, claude) = setup().await;
    for (job, exercises) in jobs() {
        let key = job.key();
        old_exercise(&state, &key).await;
        start(&state, &claude, &job).await;
        sqlx::query("DELETE FROM lessons").execute(&state.db).await.unwrap();
        claude.gate.add_permits(1);
        no_job_running(&state).await;
        assert_eq!(status(&state, &key).await.as_deref(), Some("ready"), "{key}");
        assert_eq!(live(&state, &key).await, exercises, "{key}");
        let calls = claude.calls();
        request(&state, &job).await;
        no_job_running(&state).await;
        assert_eq!(claude.calls(), calls, "{key}");
    }
}

/// Another process may have finished the same lesson first.
#[tokio::test]
async fn a_late_job_does_not_add_to_a_lesson_that_is_ready() {
    let (state, claude) = setup().await;
    for (job, _) in jobs() {
        let key = job.key();
        start(&state, &claude, &job).await;
        old_exercise(&state, &key).await;
        sqlx::query("UPDATE lessons SET status = 'ready' WHERE key = ?")
            .bind(&key)
            .execute(&state.db)
            .await
            .unwrap();
        claude.gate.add_permits(1);
        no_job_running(&state).await;
        assert_eq!(status(&state, &key).await.as_deref(), Some("ready"), "{key}");
        assert_eq!(live(&state, &key).await, 1, "{key}");
    }
}

#[tokio::test]
async fn regenerating_while_generating_waits_for_the_running_job() {
    let (state, claude) = setup().await;
    for (job, exercises) in jobs() {
        let key = job.key();
        let calls = claude.calls();
        old_exercise(&state, &key).await;
        start(&state, &claude, &job).await;
        content::regenerate(&state, &key, Some(1)).await.unwrap();
        assert_eq!(status(&state, &key).await.as_deref(), Some("generating"), "{key}");
        assert_eq!(live(&state, &key).await, 0, "{key}");
        claude.gate.add_permits(1);
        no_job_running(&state).await;
        assert_eq!(status(&state, &key).await.as_deref(), Some("ready"), "{key}");
        assert_eq!(live(&state, &key).await, exercises, "{key}");
        assert_eq!(claude.calls(), calls + 1, "{key}");
    }
}

#[tokio::test]
async fn regenerating_replaces_a_ready_lesson() {
    let (state, claude) = setup().await;
    claude.open();
    for (job, exercises) in jobs() {
        let key = job.key();
        let calls = claude.calls();
        request(&state, &job).await;
        no_job_running(&state).await;
        content::regenerate(&state, &key, Some(1)).await.unwrap();
        no_job_running(&state).await;
        assert_eq!(status(&state, &key).await.as_deref(), Some("ready"), "{key}");
        assert_eq!(live(&state, &key).await, exercises, "{key}");
        assert_eq!(claude.calls(), calls + 2, "{key}");
    }
}

#[tokio::test]
async fn a_failed_request_can_be_made_again() {
    let (state, _) = setup().await;
    let [(job, _), ..] = jobs();
    state.db.close().await;
    for _ in 0..2 {
        content::request_generation(&state, Lang::Es, job.clone(), Some(1), true)
            .await
            .unwrap_err();
        no_job_running(&state).await;
    }
}

/// axum drops a request's future when the client disconnects, which can be
/// at any point where it waits.
#[tokio::test]
async fn a_dropped_request_leaves_nothing_stuck() {
    let (state, claude) = setup().await;
    claude.open();
    let [(job, exercises), ..] = jobs();
    let key = job.key();
    for polls in 1.. {
        sqlx::query("DELETE FROM lessons").execute(&state.db).await.unwrap();
        let mut request = Box::pin(content::request_generation(
            &state,
            Lang::Es,
            job.clone(),
            Some(1),
            true,
        ));
        let mut finished = false;
        for _ in 0..polls {
            let poll = std::future::poll_fn(|cx| std::task::Poll::Ready(request.as_mut().poll(cx)));
            if poll.await.is_ready() {
                finished = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(request);
        no_job_running(&state).await;
        assert_ne!(
            status(&state, &key).await.as_deref(),
            Some("generating"),
            "dropped after {polls} polls"
        );
        self::request(&state, &job).await;
        no_job_running(&state).await;
        assert_eq!(status(&state, &key).await.as_deref(), Some("ready"));
        assert_eq!(live(&state, &key).await, exercises);
        if finished {
            return;
        }
    }
}

#[tokio::test]
async fn a_job_that_panics_counts_as_failed() {
    let (state, _) = setup().await;
    // Lesson numbers are shown from 1, which overflows here.
    let job = Job::Lesson {
        unit_id: UNIT.into(),
        index: u32::MAX,
    };
    request(&state, &job).await;
    no_job_running(&state).await;
    assert_eq!(status(&state, &job.key()).await.as_deref(), Some("failed"));
}

/// The query for finding damage done before these jobs were made safe.
#[tokio::test]
async fn the_damage_query_finds_only_damaged_lessons() {
    let (state, _) = setup().await;
    let db = &state.db;
    // (lesson, its status, and its sets as (created_at, live, deleted))
    type Sets = &'static [(i64, i64, i64)];
    let lessons: [(&str, Option<&str>, Sets); 7] = [
        ("fine", Some("ready"), &[(1000, 3, 0)]),
        ("regenerated", Some("ready"), &[(1000, 0, 3), (2000, 2, 1)]),
        ("waiting", Some("generating"), &[(1000, 0, 3)]),
        ("twice", Some("ready"), &[(1000, 3, 0), (2000, 2, 1)]),
        ("orphan", None, &[(1000, 3, 0)]),
        ("orphan-twice", None, &[(1000, 3, 0), (2000, 3, 0)]),
        ("again", Some("failed"), &[(1000, 3, 0)]),
    ];
    for (key, status, sets) in lessons {
        if let Some(status) = status {
            sqlx::query("INSERT INTO lessons (key, lang, status, updated_at) VALUES (?, 'es', ?, 0)")
                .bind(key)
                .bind(status)
                .execute(db)
                .await
                .unwrap();
        }
        for (at, live, deleted) in sets {
            for i in 0..live + deleted {
                sqlx::query(
                    "INSERT INTO exercises (id, lesson_key, lang, position, data, deleted, created_at)
                     VALUES (?, ?, 'es', ?, '{}', ?, ?)",
                )
                .bind(format!("{key}-{at}-{i}"))
                .bind(key)
                .bind(i)
                .bind(i >= *live)
                .bind(at)
                .execute(db)
                .await
                .unwrap();
            }
        }
    }
    sqlx::query(
        "INSERT INTO reports (exercise_id, user_id, reason, note, created_at) VALUES ('twice-1000-0', 1, 'other', '', 0)",
    )
    .execute(db)
    .await
    .unwrap();

    type Row = (String, String, String, String, i64, i64, String, i64, i64);
    let rows: Vec<Row> = sqlx::query_as(include_str!("../sql/find-damaged-lessons.sql"))
        .fetch_all(db)
        .await
        .unwrap();
    let found: Vec<String> = rows
        .iter()
        .map(|r| {
            let second = r.3.rsplit(':').next().unwrap();
            format!("{} | {} | {} @{second} {}+{} {} r{}", r.1, r.0, r.2, r.4, r.5, r.6, r.7)
        })
        .collect();
    assert_eq!(
        found,
        [
            "again | lesson not ready | failed @01 3+0 yes r0",
            "orphan | no lesson row | - @01 3+0 yes r0",
            "orphan-twice | no lesson row, duplicate sets | - @01 3+0  r0",
            "orphan-twice | no lesson row, duplicate sets | - @02 3+0 yes r0",
            "twice | duplicate sets | ready @01 3+0  r1",
            "twice | duplicate sets | ready @02 2+1 yes r0",
        ]
    );
}
