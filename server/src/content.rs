//! Course loading, lesson generation (Claude + validation + Piper audio),
//! and assembling a learner's lesson from shared content plus review.

use crate::db::now_ms;
use crate::llm::{self, Request};
use crate::state::AppState;
use anyhow::{Context, bail};
use lingo_core::exercise::{Exercise, Kind, Lesson, Pair};
use lingo_core::matching::tiles_of;
use lingo_core::outline::{Course, Unit, Word, lesson_key};
use lingo_core::{Lang, srs};
use rand::seq::SliceRandom;
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Load every `outline/<lang>/<level>/*.json` file into courses.
pub fn load_courses(dir: &Path) -> anyhow::Result<HashMap<Lang, Course>> {
    let mut courses = HashMap::new();
    for lang in Lang::ALL {
        let lang_dir = dir.join(lang.code());
        if !lang_dir.is_dir() {
            continue;
        }
        let mut units: Vec<Unit> = Vec::new();
        let mut level_dirs: Vec<_> = std::fs::read_dir(&lang_dir)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        level_dirs.sort();
        for level_dir in level_dirs.into_iter().filter(|p| p.is_dir()) {
            let mut files: Vec<_> = std::fs::read_dir(&level_dir)?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect();
            files.sort();
            for f in files {
                let text = std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?;
                let unit: Unit = serde_json::from_str(&text).with_context(|| format!("parsing {}", f.display()))?;
                units.push(unit);
            }
        }
        if units.is_empty() {
            continue;
        }
        let course = Course::from_units(lang, units);
        let errors = course.validate();
        if !errors.is_empty() {
            bail!("outline for {lang} is invalid:\n  {}", errors.join("\n  "));
        }
        tracing::info!(%lang, units = course.units.len(), "loaded course");
        courses.insert(lang, course);
    }
    Ok(courses)
}

// ---------------------------------------------------------------------------
// Generation

/// Shape of the model's reply (see `lesson_schema`).
#[derive(Deserialize, Debug)]
struct GenLesson {
    exercises: Vec<GenExercise>,
}

#[derive(Deserialize, Debug)]
struct GenExercise {
    kind: Kind,
    prompt: String,
    audio_text: String,
    answers: Vec<String>,
    options: Vec<String>,
    distractors: Vec<String>,
    pairs: Vec<Pair>,
    word_ids: Vec<String>,
}

fn lesson_schema() -> serde_json::Value {
    let strings = json!({"type": "array", "items": {"type": "string"}});
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["exercises"],
        "properties": {
            "exercises": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["kind", "prompt", "audio_text", "answers", "options", "distractors", "pairs", "word_ids"],
                    "properties": {
                        "kind": {"type": "string", "enum": Kind::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>()},
                        "prompt": {"type": "string"},
                        "audio_text": {"type": "string"},
                        "answers": strings,
                        "options": strings,
                        "distractors": strings,
                        "pairs": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["target", "en"],
                                "properties": {"target": {"type": "string"}, "en": {"type": "string"}}
                            }
                        },
                        "word_ids": strings
                    }
                }
            }
        }
    })
}

/// The exercise mix for the new-material part of a lesson.
const LESSON_MIX: &[(Kind, u32)] = &[
    (Kind::MultipleChoice, 2),
    (Kind::MatchPairs, 1),
    (Kind::WordBankToTarget, 2),
    (Kind::WordBankToEnglish, 1),
    (Kind::TranslateToTarget, 1),
    (Kind::TranslateToEnglish, 1),
    (Kind::FillBlank, 1),
    (Kind::ListenType, 1),
    (Kind::ListenRepeat, 1),
];

fn system_prompt(lang: Lang) -> String {
    format!(
        "You are an experienced teacher of {name} writing exercises for Lingo, a language-learning app for English speakers. \
         You teach {variety}. Every target-language sentence you write must be natural, grammatical, and something a native \
         speaker would really say; every English sentence must be natural English. Keep sentences short and at the learner's \
         level. Reply only with JSON matching the given schema.",
        name = lang.name(),
        variety = lang.variety(),
    )
}

fn word_list(words: &[Word]) -> String {
    words.iter().map(|w| format!("- {} = \"{}\" ({}; {})", w.id, w.text, w.en, w.pos)).collect::<Vec<_>>().join("\n")
}

fn lesson_prompt(course: &Course, unit: &Unit, index: u32, previous_errors: &[String]) -> String {
    let new_words = unit.lesson_words(index);
    let known: Vec<Word> = course
        .units
        .iter()
        .take_while(|u| u.id != unit.id)
        .flat_map(|u| u.words.iter().cloned())
        .chain(unit.earlier_words(index).iter().cloned())
        .collect();
    let mix = LESSON_MIX.iter().map(|(k, n)| format!("{n} × {}", k.as_str())).collect::<Vec<_>>().join(", ");
    let total: u32 = LESSON_MIX.iter().map(|(_, n)| n).sum();
    let mut p = format!(
        "Write lesson {lesson} of {count} in unit {unit_index} \"{title}\" (CEFR {level}).\n\
         Unit topic: {topic}\n\
         Grammar practised in this unit: {grammar}\n\n\
         NEW words introduced in this lesson (every one must appear in at least one exercise and be listed in its word_ids):\n{new}\n\n\
         Words the learner already KNOWS (you may use them):\n{known}\n\n\
         Sentences may use only the new words, the known words, and very common function words (articles, subject pronouns, \
         basic prepositions and conjunctions, no/sí, and the most basic forms of ser/estar/tener/haber already taught). \
         Use only grammar from this unit or earlier.\n\n\
         Write exactly {total} exercises in this mix: {mix}. Order them so the lesson starts by introducing the new words \
         (multiple_choice and match_pairs first) and builds up to full sentences.\n\n\
         Field rules per kind (use \"\" or [] for fields a kind doesn't use):\n\
         - multiple_choice: prompt is an English question such as 'Which one means \"the bread\"?' or 'What does \"el pan\" mean?'; \
         options are 3-4 short choices; answers is [the one correct option, copied exactly from options].\n\
         - match_pairs: pairs are 4-5 {{target, en}} pairs using this lesson's new words; prompt is 'Match the pairs'.\n\
         - word_bank_to_target: prompt is an English sentence; answers are its correct target-language translations; \
         distractors are 3-4 plausible wrong target-language words (not in the answer); audio_text is answers[0].\n\
         - word_bank_to_english: prompt is a target-language sentence; answers are its correct English translations; \
         distractors are 3-4 plausible wrong English words; audio_text is the prompt.\n\
         - translate_to_target: prompt is an English sentence; answers are correct target-language translations; audio_text is answers[0].\n\
         - translate_to_english: prompt is a target-language sentence; answers are correct English translations; audio_text is the prompt.\n\
         - fill_blank: prompt is a target-language sentence with exactly one gap written as ___ followed by its English \
         translation in parentheses, e.g. 'Yo ___ pan. (I eat bread.)'; answers are the word(s) that fill the gap; \
         audio_text is the full sentence.\n\
         - listen_type: audio_text is a short target-language sentence; prompt is 'Type what you hear'; answers is [audio_text] \
         plus any spellings that sound identical.\n\
         - listen_repeat: audio_text is a short target-language sentence; prompt is that same sentence; answers is [].\n\n\
         Accepted answers: list EVERY reasonable correct answer a learner might type, because anything not listed is marked \
         wrong. Include variants with and without optional subject pronouns, both tú and usted forms when English 'you' is \
         ambiguous, English contractions and full forms (I'm / I am), and equivalent word orders. Put the most natural answer \
         first. Write answers with normal capitalisation and punctuation.\n\n\
         word_ids: list the outline IDs (from the two lists above) of the new and known words each exercise practises.",
        lesson = index + 1,
        count = unit.lesson_count(),
        unit_index = unit.index,
        title = unit.title,
        level = unit.level,
        topic = unit.topic,
        grammar = unit.grammar.join("; "),
        new = word_list(new_words),
        known = if known.is_empty() { "(none yet; this is the first lesson)".to_string() } else { word_list(&known) },
    );
    if !previous_errors.is_empty() {
        p.push_str("\n\nA previous attempt was rejected for these problems; avoid them:\n- ");
        p.push_str(&previous_errors.join("\n- "));
    }
    p
}

const ENGLISH_MARKERS: &[&str] =
    &["the", "is", "are", "you", "what", "this", "with", "have", "my", "your", "and", "of", "i'm", "it's", "i"];

fn looks_english(text: &str) -> bool {
    let tiles = tiles_of(text);
    tiles.iter().filter(|t| ENGLISH_MARKERS.contains(&t.as_str())).count() >= 2
}

/// Problems with one generated exercise; empty means it is usable.
fn exercise_problems(ex: &GenExercise) -> Vec<String> {
    let mut errors = Vec::new();
    let kind = ex.kind;
    let k = kind.as_str();
    if kind != Kind::ListenRepeat && kind != Kind::MatchPairs && ex.answers.iter().all(|a| a.trim().is_empty()) {
        errors.push(format!("{k} has no accepted answer"));
    }
    if ex.prompt.trim().is_empty() && !kind.needs_audio() {
        errors.push(format!("{k} has an empty prompt"));
    }
    match kind {
        Kind::MultipleChoice => {
            if ex.options.len() < 3 {
                errors.push("multiple_choice needs 3-4 options".into());
            }
            if let Some(a) = ex.answers.first()
                && !ex.options.contains(a)
            {
                errors.push("multiple_choice: answers[0] must be one of the options".into());
            }
        }
        Kind::MatchPairs if ex.pairs.len() < 3 => errors.push("match_pairs needs 4-5 pairs".into()),
        Kind::FillBlank if !ex.prompt.contains("___") => errors.push("fill_blank: prompt must contain ___".into()),
        Kind::WordBankToTarget | Kind::WordBankToEnglish if ex.answers.first().is_some_and(|a| tiles_of(a).is_empty()) => {
            errors.push(format!("{k}: answer has no words"))
        }
        _ => {}
    }
    if kind.needs_audio() && ex.audio_text.trim().is_empty() {
        errors.push(format!("{k} needs audio_text"));
    }
    if kind.answer_in_target()
        && let Some(a) = ex.answers.iter().find(|a| looks_english(a))
    {
        errors.push(format!("{k}: answer \"{a}\" looks like English but must be in the target language"));
    }
    if kind.needs_audio() && looks_english(&ex.audio_text) {
        errors.push(format!("{k}: audio_text looks like English"));
    }
    errors
}

/// Minimum usable exercises for a lesson to be accepted.
const MIN_EXERCISES: usize = 8;

/// Drop unusable exercises, then check the lesson as a whole.
/// Returns the lesson-level problems (empty = accept) and the dropped-exercise problems.
fn validate(lesson: &mut GenLesson, new_words: &[Word]) -> (Vec<String>, Vec<String>) {
    let mut dropped = Vec::new();
    lesson.exercises.retain(|ex| {
        let problems = exercise_problems(ex);
        if problems.is_empty() {
            true
        } else {
            dropped.push(problems.join(", "));
            false
        }
    });
    let mut errors = Vec::new();
    if lesson.exercises.len() < MIN_EXERCISES {
        errors.push(format!("only {} usable exercises; expected about 11", lesson.exercises.len()));
        errors.extend(dropped.iter().cloned());
    }
    let used: HashSet<&str> = lesson.exercises.iter().flat_map(|e| e.word_ids.iter().map(String::as_str)).collect();
    for w in new_words {
        if !used.contains(w.id.as_str()) {
            errors.push(format!("new word {} (\"{}\") is not practised in any exercise's word_ids", w.id, w.text));
        }
    }
    (errors, dropped)
}

fn build_exercises(lesson: GenLesson, lang: Lang, allowed_ids: &HashSet<String>) -> Vec<Exercise> {
    let mut rng = rand::rng();
    lesson.exercises
        .into_iter()
        .map(|g| {
            let answers: Vec<String> = g.answers.into_iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
            let options = if g.kind.is_word_bank() {
                let mut tiles = answers.first().map(|a| tiles_of(a)).unwrap_or_default();
                tiles.extend(g.distractors.iter().flat_map(|d| tiles_of(d)));
                tiles.shuffle(&mut rng);
                tiles
            } else {
                g.options
            };
            let audio_text = Some(g.audio_text.trim().to_string()).filter(|t| !t.is_empty());
            Exercise {
                id: uuid::Uuid::new_v4().simple().to_string(),
                lang,
                kind: g.kind,
                prompt: g.prompt.trim().to_string(),
                audio_text,
                audio: None,
                answers,
                options,
                pairs: g.pairs,
                word_ids: g.word_ids.into_iter().filter(|id| allowed_ids.contains(id)).collect(),
            }
        })
        .collect()
}

/// Generate, validate, voice and store one lesson's shared content.
async fn generate(state: &AppState, lang: Lang, unit_id: &str, index: u32, user_id: Option<i64>) -> anyhow::Result<()> {
    let llm = llm::require(&state.llm)?;
    let course = state.courses.get(&lang).context("no course for language")?;
    let unit = course.unit(unit_id).context("unknown unit")?;
    let new_words = unit.lesson_words(index);
    let allowed: HashSet<String> = course
        .units
        .iter()
        .take_while(|u| u.id != unit.id)
        .flat_map(|u| u.words.iter())
        .chain(unit.earlier_words(index))
        .chain(new_words)
        .map(|w| w.id.clone())
        .collect();

    let mut errors: Vec<String> = Vec::new();
    let mut exercises = None;
    for attempt in 1..=3 {
        let raw: serde_json::Value = match llm
            .structured(Request {
                purpose: "lesson",
                user_id,
                effort: &state.cfg.lesson_effort,
                system: &system_prompt(lang),
                prompt: lesson_prompt(course, unit, index, &errors),
                schema: lesson_schema(),
                max_tokens: 16000,
            })
            .await
        {
            Ok(r) => r,
            Err(e) if attempt < 3 => {
                tracing::warn!("lesson {unit_id}:{index} attempt {attempt} failed: {e:#}");
                errors = vec![format!("{e:#}")];
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut reply: GenLesson = match serde_json::from_value(raw.clone()) {
            Ok(r) => r,
            Err(e) => {
                errors = vec![format!("reply didn't match the schema: {e}")];
                tracing::warn!("lesson {unit_id}:{index} attempt {attempt}: {e}; raw: {raw}");
                continue;
            }
        };
        let (lesson_errors, dropped) = validate(&mut reply, new_words);
        errors = lesson_errors;
        if !dropped.is_empty() {
            tracing::warn!("lesson {unit_id}:{index} attempt {attempt} dropped {} exercises: {}", dropped.len(), dropped.join("; "));
        }
        if !errors.is_empty() {
            tracing::debug!("lesson {unit_id}:{index} attempt {attempt} raw reply: {raw}");
        }
        if errors.is_empty() {
            exercises = Some(build_exercises(reply, lang, &allowed));
            break;
        }
        tracing::warn!("lesson {unit_id}:{index} attempt {attempt} rejected: {}", errors.join("; "));
    }
    let Some(mut exercises) = exercises else {
        bail!("generated lesson failed validation 3 times: {}", errors.join("; "));
    };

    if let Some(tts) = state.tts.as_ref().filter(|t| t.has_voice(lang)) {
        for ex in exercises.iter_mut() {
            if let Some(text) = &ex.audio_text {
                match tts.synthesize(lang, text).await {
                    Ok(id) => ex.audio = Some(id),
                    Err(e) => tracing::warn!("audio for \"{text}\" failed: {e:#}"),
                }
            }
        }
    }

    let key = lesson_key(unit_id, index);
    let now = now_ms();
    let mut tx = state.db.begin().await?;
    for (pos, ex) in exercises.iter().enumerate() {
        insert_exercise(&mut tx, &key, pos as i64, ex, now).await?;
    }
    sqlx::query("UPDATE lessons SET status = 'ready', error = NULL, updated_at = ? WHERE key = ?")
        .bind(now)
        .bind(&key)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(key, exercises = exercises.len(), "lesson ready");
    Ok(())
}

pub async fn insert_exercise(
    tx: &mut sqlx::SqliteConnection,
    lesson_key: &str,
    position: i64,
    ex: &Exercise,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO exercises (id, lesson_key, lang, position, data, created_at) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(&ex.id)
        .bind(lesson_key)
        .bind(ex.lang.code())
        .bind(position)
        .bind(serde_json::to_string(ex).unwrap_or_default())
        .bind(now)
        .execute(&mut *tx)
        .await?;
    set_exercise_words(tx, ex).await
}

pub async fn set_exercise_words(tx: &mut sqlx::SqliteConnection, ex: &Exercise) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM exercise_words WHERE exercise_id = ?").bind(&ex.id).execute(&mut *tx).await?;
    for w in ex.word_ids.iter().collect::<HashSet<_>>() {
        sqlx::query("INSERT INTO exercise_words (exercise_id, word_id) VALUES (?, ?)")
            .bind(&ex.id)
            .bind(w)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// Start generating a lesson in the background unless it is ready or underway.
/// A lesson whose generation failed is only retried when `retry_failed` is set
/// (an explicit retry by the learner or a regenerate by the admin), never by prefetch.
pub async fn request_generation(
    state: &AppState,
    lang: Lang,
    unit_id: &str,
    index: u32,
    user_id: Option<i64>,
    retry_failed: bool,
) -> anyhow::Result<()> {
    if state.llm.is_none() {
        return Ok(());
    }
    let key = lesson_key(unit_id, index);
    {
        let mut inflight = state.inflight.lock().expect("inflight lock");
        if !inflight.insert(key.clone()) {
            return Ok(());
        }
    }
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM lessons WHERE key = ?").bind(&key).fetch_optional(&state.db).await?;
    if status.as_deref() == Some("ready") || (status.as_deref() == Some("failed") && !retry_failed) {
        state.inflight.lock().expect("inflight lock").remove(&key);
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO lessons (key, lang, status, error, updated_at) VALUES (?, ?, 'generating', NULL, ?)
         ON CONFLICT(key) DO UPDATE SET status = 'generating', error = NULL, updated_at = excluded.updated_at",
    )
    .bind(&key)
    .bind(lang.code())
    .bind(now_ms())
    .execute(&state.db)
    .await?;

    let state = state.clone();
    let unit_id = unit_id.to_string();
    tokio::spawn(async move {
        let _permit = state.gen_permits.clone().acquire_owned().await;
        tracing::info!(key, "generating lesson");
        if let Err(e) = generate(&state, lang, &unit_id, index, user_id).await {
            tracing::error!(key, "lesson generation failed: {e:#}");
            let _ = sqlx::query("UPDATE lessons SET status = 'failed', error = ?, updated_at = ? WHERE key = ?")
                .bind(format!("{e:#}"))
                .bind(now_ms())
                .bind(&key)
                .execute(&state.db)
                .await;
        }
        state.inflight.lock().expect("inflight lock").remove(&key);
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Assembly

pub enum LessonStatus {
    Ready(Vec<Exercise>),
    Generating,
    Failed(String),
    Missing,
}

/// The shared exercises of a lesson, if generated.
pub async fn lesson_content(state: &AppState, key: &str) -> anyhow::Result<LessonStatus> {
    let row: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT status, error FROM lessons WHERE key = ?").bind(key).fetch_optional(&state.db).await?;
    Ok(match row {
        None => LessonStatus::Missing,
        Some((s, _)) if s == "generating" => LessonStatus::Generating,
        Some((s, e)) if s == "failed" => LessonStatus::Failed(e.unwrap_or_default()),
        Some(_) => {
            let rows: Vec<(String,)> = sqlx::query_as(
                "SELECT data FROM exercises WHERE lesson_key = ? AND deleted = 0 ORDER BY position",
            )
            .bind(key)
            .fetch_all(&state.db)
            .await?;
            LessonStatus::Ready(rows.into_iter().filter_map(|(d,)| serde_json::from_str(&d).ok()).collect())
        }
    })
}

/// Exercise IDs this user reported that haven't been resolved yet.
async fn hidden_for(state: &AppState, user_id: i64) -> anyhow::Result<HashSet<String>> {
    let rows: Vec<(String,)> = sqlx::query_as("SELECT exercise_id FROM reports WHERE user_id = ? AND resolved = 0")
        .bind(user_id)
        .fetch_all(&state.db)
        .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

fn usable(ex: &Exercise, hidden: &HashSet<String>) -> bool {
    !hidden.contains(&ex.id) && !(ex.kind.needs_audio() && ex.audio.is_none())
}

/// How many review exercises to mix into a lesson (about 30%).
const REVIEW_COUNT: usize = 4;

/// Build a learner's lesson: shared new material plus review of due words.
pub async fn assemble(
    state: &AppState,
    user_id: i64,
    lang: Lang,
    unit: &Unit,
    index: u32,
    shared: Vec<Exercise>,
) -> anyhow::Result<Lesson> {
    let hidden = hidden_for(state, user_id).await?;
    let mut exercises: Vec<Exercise> = shared.into_iter().filter(|e| usable(e, &hidden)).collect();

    // Review: one exercise per due word, from the shared per-word pool.
    let events = crate::handlers::load_events(&state.db, user_id).await?;
    let cards = srs::cards(&events);
    let lesson_word_ids: HashSet<&str> = unit.lesson_words(index).iter().map(|w| w.id.as_str()).collect();
    let in_lesson: HashSet<String> = exercises.iter().map(|e| e.id.clone()).collect();
    let mut chosen: HashSet<String> = HashSet::new();
    let mut reviews = Vec::new();
    for word_id in srs::due_words(&cards, now_ms()) {
        if reviews.len() >= REVIEW_COUNT {
            break;
        }
        if lesson_word_ids.contains(word_id.as_str()) {
            continue;
        }
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT e.data FROM exercise_words w JOIN exercises e ON e.id = w.exercise_id
             WHERE w.word_id = ? AND e.lang = ? AND e.deleted = 0 ORDER BY random() LIMIT 8",
        )
        .bind(&word_id)
        .bind(lang.code())
        .fetch_all(&state.db)
        .await?;
        let pick = rows
            .into_iter()
            .filter_map(|(d,)| serde_json::from_str::<Exercise>(&d).ok())
            .find(|e| usable(e, &hidden) && !in_lesson.contains(&e.id) && !chosen.contains(&e.id) && e.kind != Kind::MatchPairs);
        if let Some(ex) = pick {
            chosen.insert(ex.id.clone());
            reviews.push(ex);
        }
    }
    let review_count = reviews.len() as u32;
    // Spread review items through the second half of the lesson.
    for (k, ex) in reviews.into_iter().enumerate() {
        let pos = (4 + k * 3).min(exercises.len());
        exercises.insert(pos, ex);
    }
    Ok(Lesson { unit_id: unit.id.clone(), lesson_index: index, exercises, review_count })
}

/// Mark a lesson's exercises deleted and generate it again.
pub async fn regenerate(state: &AppState, key: &str, user_id: Option<i64>) -> anyhow::Result<()> {
    let (unit_id, index) = key.rsplit_once(':').context("bad lesson key")?;
    let index: u32 = index.parse()?;
    let lang: Lang = unit_id.split('-').next().unwrap_or_default().parse().map_err(anyhow::Error::msg)?;
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "UPDATE reports SET resolved = 1 WHERE exercise_id IN (SELECT id FROM exercises WHERE lesson_key = ?)",
    )
    .bind(key)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE exercises SET deleted = 1 WHERE lesson_key = ?").bind(key).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM lessons WHERE key = ?").bind(key).execute(&mut *tx).await?;
    tx.commit().await?;
    request_generation(state, lang, unit_id, index, user_id, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_detection() {
        assert!(looks_english("I am eating the bread."));
        assert!(!looks_english("Yo como el pan."));
        assert!(!looks_english("¿Cómo estás?"));
    }

    fn mk(kind: Kind, answers: &[&str], words: &[&str]) -> GenExercise {
        GenExercise {
            kind,
            prompt: "p ___".into(),
            audio_text: "Hola.".into(),
            answers: answers.iter().map(|s| s.to_string()).collect(),
            options: vec![],
            distractors: vec![],
            pairs: vec![],
            word_ids: words.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn word(id: &str) -> Word {
        Word { id: id.into(), text: id.into(), en: id.into(), pos: String::new() }
    }

    #[test]
    fn broken_exercises_are_dropped_not_fatal() {
        let mut exercises: Vec<_> = (0..9).map(|_| mk(Kind::TranslateToTarget, &["Hola."], &["es.hola"])).collect();
        exercises.push(mk(Kind::MultipleChoice, &[], &["es.hola"]));
        let mut lesson = GenLesson { exercises };
        let (errors, dropped) = validate(&mut lesson, &[word("es.hola")]);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(dropped.len(), 1);
        assert_eq!(lesson.exercises.len(), 9);
    }

    #[test]
    fn too_few_or_missing_words_rejects_lesson() {
        let mut lesson = GenLesson { exercises: vec![mk(Kind::TranslateToTarget, &["Hola."], &["es.hola"])] };
        let (errors, _) = validate(&mut lesson, &[word("es.hola"), word("es.adios")]);
        assert_eq!(errors.len(), 2, "{errors:?}");
    }

    #[test]
    fn schema_kinds_match_core() {
        let s = lesson_schema();
        let kinds = &s["properties"]["exercises"]["items"]["properties"]["kind"]["enum"];
        assert_eq!(kinds.as_array().map(Vec::len), Some(Kind::ALL.len()));
    }
}
