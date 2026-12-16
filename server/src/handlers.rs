//! Learner-facing API handlers.

use crate::auth::AuthUser;
use crate::content::{self, Job, LessonStatus, PoolStatus};
use crate::db::now_ms;
use crate::error::{AppError, AppResult};
use crate::llm::{self, Request};
use crate::state::AppState;
use axum::Json;
use axum::extract::{Path, Query, State};
use lingo_core::api::{
    DisputeReq, DisputeResp, EventsResp, LessonResp, Ok as OkResp, ReportReq, SkipTest, SkipTestResp, SpeakResp,
    StoryResp,
};
use lingo_core::events::{Event, SkippedUnit};
use lingo_core::exercise::{Exercise, Lesson};
use lingo_core::matching::{self, Verdict};
use lingo_core::outline::{Course, lesson_key};
use lingo_core::{Lang, progress};
use serde::Deserialize;
use serde_json::json;
use sqlx::SqlitePool;

pub async fn load_events(db: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<Event>> {
    let rows: Vec<(String,)> = sqlx::query_as("SELECT data FROM events WHERE user_id = ? ORDER BY at")
        .bind(user_id)
        .fetch_all(db)
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(d,)| serde_json::from_str(&d).ok())
        .collect())
}

fn parse_lang(lang: &str) -> AppResult<Lang> {
    lang.parse().map_err(|_| AppError::not_found("Language"))
}

fn course(state: &AppState, lang: Lang) -> AppResult<&Course> {
    state.courses.get(&lang).ok_or_else(|| AppError::not_found("Course"))
}

pub async fn list_courses(State(state): State<AppState>, _user: AuthUser) -> Json<Vec<lingo_core::api::CourseInfo>> {
    let mut list: Vec<_> = state
        .courses
        .values()
        .map(|c| {
            let mut levels: Vec<_> = c.units.iter().map(|u| u.level).collect();
            levels.dedup();
            lingo_core::api::CourseInfo {
                lang: c.lang,
                units: c.units.len() as u32,
                levels,
            }
        })
        .collect();
    list.sort_by_key(|c| c.lang);
    Json(list)
}

pub async fn get_course(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(lang): Path<String>,
) -> AppResult<Json<Course>> {
    let lang = parse_lang(&lang)?;
    Ok(Json(course(&state, lang)?.clone()))
}

#[derive(Deserialize)]
pub struct TzQuery {
    #[serde(default)]
    tz: i32,
}

pub async fn get_progress(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<TzQuery>,
) -> AppResult<Json<progress::Progress>> {
    let events = load_events(&state.db, user.id).await?;
    Ok(Json(progress::compute(
        &events,
        now_ms(),
        q.tz.clamp(-14 * 60, 14 * 60),
    )))
}

pub async fn get_events(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Vec<Event>>> {
    Ok(Json(load_events(&state.db, user.id).await?))
}

#[derive(serde::Deserialize)]
pub struct SinceQuery {
    #[serde(default)]
    since: i64,
}

pub async fn get_sync(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<SinceQuery>,
) -> AppResult<Json<lingo_core::api::SyncResp>> {
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT data, received_at FROM events WHERE user_id = ? AND received_at >= ? ORDER BY at")
            .bind(user.id)
            .bind(q.since)
            .fetch_all(&state.db)
            .await?;
    let cursor = rows.iter().map(|(_, r)| *r).max().unwrap_or(q.since);
    let events = rows
        .into_iter()
        .filter_map(|(d, _)| serde_json::from_str(&d).ok())
        .collect();
    Ok(Json(lingo_core::api::SyncResp { events, cursor }))
}

pub async fn post_events(
    State(state): State<AppState>,
    user: AuthUser,
    Json(events): Json<Vec<Event>>,
) -> AppResult<Json<EventsResp>> {
    if events.len() > 1000 {
        return Err(AppError::bad_request("Too many events in one request."));
    }
    let now = now_ms();
    let mut accepted = 0;
    let mut tx = state.db.begin().await?;
    for ev in &events {
        if ev.id.is_empty() || ev.id.len() > 64 {
            return Err(AppError::bad_request("Invalid event id."));
        }
        // Reject events from the future (allowing for clock skew).
        if ev.at > now + 10 * 60_000 {
            return Err(AppError::bad_request("Event time is in the future."));
        }
        let res =
            sqlx::query("INSERT OR IGNORE INTO events (user_id, id, at, data, received_at) VALUES (?, ?, ?, ?, ?)")
                .bind(user.id)
                .bind(&ev.id)
                .bind(ev.at)
                .bind(serde_json::to_string(ev).unwrap_or_default())
                .bind(now)
                .execute(&mut *tx)
                .await?;
        accepted += res.rows_affected() as u32;
    }
    tx.commit().await?;
    Ok(Json(EventsResp { accepted }))
}

#[derive(Deserialize)]
pub struct RetryQuery {
    #[serde(default)]
    retry: bool,
}

pub async fn get_lesson(
    State(state): State<AppState>,
    user: AuthUser,
    Path((unit_id, index)): Path<(String, u32)>,
    Query(q): Query<RetryQuery>,
) -> AppResult<Json<LessonResp>> {
    let lang = parse_lang(unit_id.split('-').next().unwrap_or_default())?;
    let course = course(&state, lang)?;
    let unit = course.unit(&unit_id).ok_or_else(|| AppError::not_found("Unit"))?;
    if index >= unit.lesson_count() {
        return Err(AppError::not_found("Lesson"));
    }
    let key = lesson_key(&unit_id, index);

    // Generate ahead so the next lessons (and the unit's story, near its end)
    // are ready when the learner gets there.
    let mut ahead: Vec<Job> = course
        .next_lessons(&unit_id, index, state.cfg.prefetch)
        .into_iter()
        .map(|(unit_id, index)| Job::Lesson { unit_id, index })
        .collect();
    if index + 2 >= unit.lesson_count() {
        ahead.insert(
            0,
            Job::Story {
                unit_id: unit_id.clone(),
            },
        );
    }
    for job in ahead {
        if let Err(e) = content::request_generation(&state, lang, job.clone(), Some(user.id), false).await {
            tracing::warn!("prefetch {}: {e:#}", job.key());
        }
    }

    let resp = match content::lesson_content(&state, &key).await? {
        LessonStatus::Ready(shared) => LessonResp::Ready {
            lesson: content::assemble(&state, user.id, lang, unit, index, shared).await?,
        },
        LessonStatus::Generating => LessonResp::Generating,
        LessonStatus::Failed(error) if !q.retry => LessonResp::Failed { error },
        LessonStatus::Failed(_) | LessonStatus::Missing => {
            if state.llm.is_none() {
                return Ok(Json(LessonResp::Failed {
                    error: "The server has no Claude API key configured.".into(),
                }));
            }
            content::request_generation(
                &state,
                lang,
                Job::Lesson {
                    unit_id: unit_id.clone(),
                    index,
                },
                Some(user.id),
                true,
            )
            .await?;
            LessonResp::Generating
        }
    };
    Ok(Json(resp))
}

pub async fn get_practice(
    State(state): State<AppState>,
    user: AuthUser,
    Path(lang): Path<String>,
) -> AppResult<Json<Lesson>> {
    let lang = parse_lang(&lang)?;
    let lesson = content::practice(&state, user.id, lang).await?;
    if lesson.exercises.is_empty() {
        return Err(AppError::new(
            axum::http::StatusCode::NOT_FOUND,
            "There's nothing to practise yet. Finish a lesson first: practice uses the words you've learnt.",
        ));
    }
    Ok(Json(lesson))
}

pub async fn get_skip_test(
    State(state): State<AppState>,
    user: AuthUser,
    Path(target_unit_id): Path<String>,
    Query(q): Query<RetryQuery>,
) -> AppResult<Json<SkipTestResp>> {
    let lang = content::unit_lang(&target_unit_id).ok_or_else(|| AppError::not_found("Unit"))?;
    let course = course(&state, lang)?;
    let target = course
        .units
        .iter()
        .position(|u| u.id == target_unit_id)
        .ok_or_else(|| AppError::not_found("Unit"))?;
    let events = load_events(&state.db, user.id).await?;
    let progress = progress::compute(&events, now_ms(), 0);
    let current_unit = course
        .lesson_path()
        .into_iter()
        .find(|(u, i)| !progress.is_completed(u, *i))
        .map(|(u, _)| u)
        .ok_or_else(|| AppError::bad_request("You've already finished every unit."))?;
    let current = course.units.iter().position(|u| u.id == current_unit).unwrap_or(0);
    if target <= current {
        return Err(AppError::bad_request("This unit is already open."));
    }
    let units: Vec<_> = course.units[current..target].iter().collect();
    let resp = match content::unit_test_pools(&state, user.id, lang, &units, q.retry).await? {
        PoolStatus::Generating { ready, total } => SkipTestResp::Generating { ready, total },
        PoolStatus::Failed(error) => SkipTestResp::Failed { error },
        PoolStatus::Ready(pools) => {
            let exercises = content::sample_skip_test(pools);
            if exercises.is_empty() {
                SkipTestResp::Failed {
                    error: "No questions are available for these units.".into(),
                }
            } else {
                SkipTestResp::Ready {
                    test: SkipTest {
                        target_unit_id,
                        units: units
                            .iter()
                            .map(|u| SkippedUnit {
                                unit_id: u.id.clone(),
                                lessons: u.lesson_count(),
                            })
                            .collect(),
                        words: units
                            .iter()
                            .flat_map(|u| u.words.iter().map(|w| w.id.clone()))
                            .collect(),
                        exercises,
                    },
                }
            }
        }
    };
    Ok(Json(resp))
}

pub async fn get_story(
    State(state): State<AppState>,
    user: AuthUser,
    Path(unit_id): Path<String>,
    Query(q): Query<RetryQuery>,
) -> AppResult<Json<StoryResp>> {
    let lang = content::unit_lang(&unit_id).ok_or_else(|| AppError::not_found("Unit"))?;
    course(&state, lang)?
        .unit(&unit_id)
        .ok_or_else(|| AppError::not_found("Unit"))?;
    let job = Job::Story {
        unit_id: unit_id.clone(),
    };
    let status = match content::lesson_content(&state, &job.key()).await? {
        LessonStatus::Ready(_) => match content::story_content(&state, user.id, &unit_id).await? {
            Some(story) => return Ok(Json(StoryResp::Ready { story })),
            None => LessonStatus::Missing,
        },
        other => other,
    };
    let resp = match status {
        LessonStatus::Generating | LessonStatus::Ready(_) => StoryResp::Generating,
        LessonStatus::Failed(error) if !q.retry => StoryResp::Failed { error },
        LessonStatus::Failed(_) | LessonStatus::Missing => {
            if state.llm.is_none() {
                return Ok(Json(StoryResp::Failed {
                    error: "The server has no Claude API key configured.".into(),
                }));
            }
            content::request_generation(&state, lang, job, Some(user.id), true).await?;
            StoryResp::Generating
        }
    };
    Ok(Json(resp))
}

pub async fn load_exercise(db: &SqlitePool, id: &str) -> AppResult<(Exercise, String)> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT data, lesson_key FROM exercises WHERE id = ? AND deleted = 0")
            .bind(id)
            .fetch_optional(db)
            .await?;
    let (data, key) = row.ok_or_else(|| AppError::not_found("Exercise"))?;
    let ex = serde_json::from_str(&data).map_err(|e| anyhow::anyhow!("bad exercise JSON: {e}"))?;
    Ok((ex, key))
}

pub async fn save_exercise(db: &SqlitePool, ex: &Exercise) -> AppResult<()> {
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE exercises SET data = ? WHERE id = ?")
        .bind(serde_json::to_string(ex).unwrap_or_default())
        .bind(&ex.id)
        .execute(&mut *tx)
        .await?;
    content::set_exercise_words(&mut tx, ex).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
struct DisputeVerdict {
    correct: bool,
    explanation: String,
}

pub async fn dispute(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<DisputeReq>,
) -> AppResult<Json<DisputeResp>> {
    let answer = req.answer.trim();
    if answer.is_empty() || answer.chars().count() > 300 {
        return Err(AppError::bad_request("Answer must be 1-300 characters."));
    }
    let (mut stored, _) = load_exercise(&state.db, &req.exercise_id).await?;
    let ex = if req.without_audio {
        stored
            .as_word_bank()
            .ok_or_else(|| AppError::bad_request("This exercise has no word-bank form."))?
    } else {
        stored.clone()
    };
    if !(ex.kind.is_typed() || ex.kind.is_word_bank()) {
        return Err(AppError::bad_request("This exercise can't be disputed."));
    }
    if matching::check(answer, &ex.answers).is_correct() {
        return Ok(Json(DisputeResp {
            accepted: true,
            explanation: "That answer is already accepted.".into(),
        }));
    }
    let llm = llm::require(&state.llm)
        .map_err(|e| AppError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, e.to_string()))?;
    let lang = ex.lang;
    let system = format!(
        "You are a fair and careful teacher of {} ({}) checking a learner's answer in a language-learning app. \
         Accept the answer only if it is correct, grammatical and means the same as the expected answers in this context. \
         Ignore differences in accents, punctuation and capitalisation. Reply only with JSON matching the schema; \
         the explanation is 1-2 short sentences in English addressed to the learner.",
        lang.name(),
        lang.variety()
    );
    let prompt = format!(
        "Exercise type: {kind}\nPrompt shown to the learner: {prompt}\nAccepted answers: {answers}\nLearner's answer: {answer}\n\n\
         Is the learner's answer also correct?",
        kind = ex.kind.as_str(),
        prompt = ex.prompt,
        answers = serde_json::to_string(&ex.answers).unwrap_or_default(),
    );
    let verdict: DisputeVerdict = llm
        .structured(Request {
            purpose: "dispute",
            user_id: Some(user.id),
            effort: &state.cfg.dispute_effort,
            system: &system,
            prompt,
            schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["correct", "explanation"],
                "properties": {"correct": {"type": "boolean"}, "explanation": {"type": "string"}}
            }),
            max_tokens: 4000,
        })
        .await
        .map_err(|e| {
            tracing::error!("dispute failed: {e:#}");
            AppError::new(
                axum::http::StatusCode::BAD_GATEWAY,
                "Couldn't check your answer right now. Please try again.",
            )
        })?;
    if verdict.correct {
        // Store with the punctuation/capitalisation of the canonical answer's style left to the learner's input.
        if !matches!(matching::check(answer, &ex.answers), Verdict::Correct) {
            match stored.without_audio.as_mut().filter(|_| req.without_audio) {
                Some(w) => w.answers.push(answer.to_string()),
                None => stored.answers.push(answer.to_string()),
            }
            save_exercise(&state.db, &stored).await?;
        }
        tracing::info!(exercise = ex.id, answer, "dispute accepted");
    }
    Ok(Json(DisputeResp {
        accepted: verdict.correct,
        explanation: verdict.explanation,
    }))
}

/// Score a recording of a listen-and-repeat sentence. The body is the
/// recording as the browser made it (WebM, Ogg or MP4); axum caps it at 2 MB.
pub async fn speak(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(exercise_id): Path<String>,
    audio: axum::body::Bytes,
) -> AppResult<Json<SpeakResp>> {
    let speech = state.speech.as_ref().ok_or_else(|| {
        AppError::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "Speech scoring isn't set up on this server.",
        )
    })?;
    if audio.len() < 1000 {
        return Err(AppError::bad_request("The recording is empty."));
    }
    let (ex, _) = load_exercise(&state.db, &exercise_id).await?;
    if ex.kind != lingo_core::exercise::Kind::ListenRepeat {
        return Err(AppError::bad_request("This exercise isn't a speaking one."));
    }
    let target = ex
        .audio_text
        .clone()
        .or_else(|| ex.canonical_answer().map(str::to_string))
        .unwrap_or_else(|| ex.prompt.clone());
    let transcript = speech.transcribe(ex.lang, audio.to_vec()).await.map_err(|e| {
        tracing::warn!("speech recognition failed: {e:#}");
        AppError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            "Couldn't check your recording. Try again, or skip this one.",
        )
    })?;
    let score = lingo_core::speech::score(&target, &transcript);
    tracing::info!(exercise_id, heard = score.heard, total = score.total, "speech scored");
    Ok(Json(SpeakResp { transcript, score }))
}

pub async fn report(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<ReportReq>,
) -> AppResult<Json<OkResp>> {
    load_exercise(&state.db, &req.exercise_id).await?;
    let note: String = req.note.chars().take(1000).collect();
    sqlx::query("INSERT INTO reports (exercise_id, user_id, reason, note, created_at) VALUES (?, ?, ?, ?, ?)")
        .bind(&req.exercise_id)
        .bind(user.id)
        .bind(req.reason.as_str())
        .bind(note)
        .bind(now_ms())
        .execute(&state.db)
        .await?;
    Ok(Json(OkResp { ok: true }))
}
