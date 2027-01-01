//! Course loading, lesson generation (Claude + validation + Piper audio),
//! and assembling a learner's lesson from shared content plus review.

use crate::db::now_ms;
use crate::llm::{self, Request};
use crate::state::AppState;
use anyhow::{Context, anyhow, bail};
use lingo_core::exercise::{Exercise, Kind, Lesson, Pair, WithoutAudio};
use lingo_core::matching::tiles_of;
use lingo_core::outline::{Course, Unit, Word, lesson_key};
use lingo_core::story::{Story, StoryLine};
use lingo_core::{Lang, srs};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

/// Load every `outline/<lang>/<level>/*.json` file into courses.
pub fn load_courses(dir: &Path) -> anyhow::Result<HashMap<Lang, Course>> {
    let mut courses = HashMap::new();
    for lang in Lang::ALL {
        let lang_dir = dir.join(lang.code());
        if !lang_dir.is_dir() {
            continue;
        }
        let mut units: Vec<Unit> = Vec::new();
        let mut level_dirs: Vec<_> = std::fs::read_dir(&lang_dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();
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
    /// listen_type and listen_repeat: English translations of audio_text.
    translations: Vec<String>,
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
                    "required": ["kind", "prompt", "audio_text", "answers", "options", "distractors", "translations", "pairs", "word_ids"],
                    "properties": {
                        "kind": {"type": "string", "enum": Kind::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>()},
                        "prompt": {"type": "string"},
                        "audio_text": {"type": "string"},
                        "answers": strings,
                        "options": strings,
                        "distractors": strings,
                        "translations": strings,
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
    words
        .iter()
        .map(|w| format!("- {} = \"{}\" ({}; {})", w.id, w.text, w.en, w.pos))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Words taught before this point in the course (all earlier units, plus
/// `extra` from the current one).
fn known_words<'a>(course: &'a Course, unit: &Unit, extra: &'a [Word]) -> Vec<Word> {
    course
        .units
        .iter()
        .take_while(|u| u.id != unit.id)
        .flat_map(|u| u.words.iter().cloned())
        .chain(extra.iter().cloned())
        .collect()
}

fn vocabulary_rule(lang: Lang) -> String {
    let basics = match lang {
        Lang::Es => "no/sí, and the most basic forms of ser/estar/tener/haber already taught",
        Lang::Fr => "ne…pas/oui/non, and the most basic forms of être/avoir/aller already taught",
    };
    format!(
        "Sentences may use only the listed words and very common function words (articles, subject pronouns, basic \
         prepositions and conjunctions, {basics}). Use only grammar from this unit or earlier."
    )
}

/// How each exercise kind's fields are filled in.
const FIELD_RULES: &str = "Field rules per kind (use \"\" or [] for fields a kind doesn't use):\n\
     - multiple_choice: prompt is an English question such as 'Which one means \"the bread\"?' or 'What does \"el pan\" mean?'; \
     options are 3-4 short choices; answers is [the one correct option, copied exactly from options].\n\
     - match_pairs: pairs are 4-5 {target, en} pairs; prompt is 'Match the pairs'.\n\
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
     - listen_repeat: audio_text is a short target-language sentence; prompt is that same sentence; answers is [].\n\
     - For listen_type and listen_repeat only: translations are the correct English translations of audio_text, and \
     distractors are 3-4 plausible wrong English words (not in the first translation). They are used when the learner \
     can't listen or speak and builds the English sentence from word tiles instead.\n\n\
     Accepted answers: list EVERY reasonable correct answer a learner might type, because anything not listed is marked \
     wrong. Include variants with and without optional subject pronouns, both informal and formal 'you' forms when English \
     'you' is ambiguous, English contractions and full forms (I'm / I am), and equivalent word orders. Put the most natural \
     answer first. Write answers with normal capitalisation and punctuation.\n\n\
     word_ids: list the outline IDs (from the word lists above) of the words each exercise practises.";

fn mix_text(mix: &[(Kind, u32)]) -> (String, u32) {
    let text = mix
        .iter()
        .map(|(k, n)| format!("{n} × {}", k.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    (text, mix.iter().map(|(_, n)| n).sum())
}

fn with_errors(mut p: String, previous_errors: &[String]) -> String {
    if !previous_errors.is_empty() {
        p.push_str("\n\nA previous attempt was rejected for these problems; avoid them:\n- ");
        p.push_str(&previous_errors.join("\n- "));
    }
    p
}

fn lesson_prompt(course: &Course, unit: &Unit, index: u32, previous_errors: &[String]) -> String {
    let known = known_words(course, unit, unit.earlier_words(index));
    let (mix, total) = mix_text(LESSON_MIX);
    let p = format!(
        "Write lesson {lesson} of {count} in unit {unit_index} \"{title}\" (CEFR {level}).\n\
         Unit topic: {topic}\n\
         Grammar practised in this unit: {grammar}\n\n\
         NEW words introduced in this lesson (every one must appear in at least one exercise and be listed in its word_ids):\n{new}\n\n\
         Words the learner already KNOWS (you may use them):\n{known}\n\n\
         {vocab}\n\n\
         Write exactly {total} exercises in this mix: {mix}. Order them so the lesson starts by introducing the new words \
         (multiple_choice and match_pairs first) and builds up to full sentences. match_pairs uses this lesson's new words.\n\n\
         {FIELD_RULES}",
        lesson = index + 1,
        count = unit.lesson_count(),
        unit_index = unit.index,
        title = unit.title,
        level = unit.level,
        topic = unit.topic,
        grammar = unit.grammar.join("; "),
        new = word_list(unit.lesson_words(index)),
        known = if known.is_empty() {
            "(none yet; this is the first lesson)".to_string()
        } else {
            word_list(&known)
        },
        vocab = vocabulary_rule(course.lang),
    );
    with_errors(p, previous_errors)
}

/// The exercise mix for a unit's skip-test question pool (all auto-scored).
const UNIT_TEST_MIX: &[(Kind, u32)] = &[
    (Kind::MultipleChoice, 3),
    (Kind::WordBankToTarget, 2),
    (Kind::WordBankToEnglish, 2),
    (Kind::TranslateToTarget, 2),
    (Kind::TranslateToEnglish, 1),
    (Kind::FillBlank, 1),
    (Kind::ListenType, 1),
];

fn unit_test_prompt(course: &Course, unit: &Unit, previous_errors: &[String]) -> String {
    let known = known_words(course, unit, &[]);
    let (mix, total) = mix_text(UNIT_TEST_MIX);
    let p = format!(
        "Write a test on the whole of unit {unit_index} \"{title}\" (CEFR {level}), for a learner who wants to skip \
         this unit and must show they already know it.\n\
         Unit topic: {topic}\n\
         Grammar of this unit: {grammar}\n\n\
         Words of this unit:\n{unit_words}\n\n\
         Words from earlier units (you may use them):\n{known}\n\n\
         {vocab}\n\n\
         Write exactly {total} exercises in this mix: {mix}. Each exercise should test different words and grammar \
         points, so that together they cover as much of the unit as possible. Make the sentences typical of the unit, \
         neither trick questions nor trivially easy.\n\n\
         {FIELD_RULES}",
        unit_index = unit.index,
        title = unit.title,
        level = unit.level,
        topic = unit.topic,
        grammar = unit.grammar.join("; "),
        unit_words = word_list(&unit.words),
        known = if known.is_empty() {
            "(none; this is the first unit)".to_string()
        } else {
            word_list(&known)
        },
        vocab = vocabulary_rule(course.lang),
    );
    with_errors(p, previous_errors)
}

const ENGLISH_MARKERS: &[&str] = &[
    "the", "is", "are", "you", "what", "this", "with", "have", "my", "your", "and", "of", "i'm", "it's", "i",
];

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
        Kind::WordBankToTarget | Kind::WordBankToEnglish
            if ex.answers.first().is_some_and(|a| tiles_of(a).is_empty()) =>
        {
            errors.push(format!("{k}: answer has no words"))
        }
        _ => {}
    }
    if kind.needs_audio() && ex.audio_text.trim().is_empty() {
        errors.push(format!("{k} needs audio_text"));
    }
    if kind.needs_audio() && ex.translations.first().is_none_or(|t| tiles_of(t).is_empty()) {
        errors.push(format!("{k} needs English translations"));
    }
    if kind.answer_in_target()
        && let Some(a) = ex.answers.iter().find(|a| looks_english(a))
    {
        errors.push(format!(
            "{k}: answer \"{a}\" looks like English but must be in the target language"
        ));
    }
    if kind.needs_audio() && looks_english(&ex.audio_text) {
        errors.push(format!("{k}: audio_text looks like English"));
    }
    errors
}

/// Minimum usable exercises for a lesson to be accepted.
const MIN_EXERCISES: usize = 8;
const MIN_TEST_EXERCISES: usize = 9;

/// Drop unusable exercises, then check the lesson as a whole.
/// Returns the lesson-level problems (empty = accept) and the dropped-exercise problems.
fn validate(lesson: &mut GenLesson, new_words: &[Word], min: usize) -> (Vec<String>, Vec<String>) {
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
    if lesson.exercises.len() < min {
        errors.push(format!(
            "only {} usable exercises; expected at least {min}",
            lesson.exercises.len()
        ));
        errors.extend(dropped.iter().cloned());
    }
    let used: HashSet<&str> = lesson
        .exercises
        .iter()
        .flat_map(|e| e.word_ids.iter().map(String::as_str))
        .collect();
    for w in new_words {
        if !used.contains(w.id.as_str()) {
            errors.push(format!(
                "new word {} (\"{}\") is not practised in any exercise's word_ids",
                w.id, w.text
            ));
        }
    }
    (errors, dropped)
}

fn build_exercises(lesson: GenLesson, lang: Lang, allowed_ids: &HashSet<String>) -> Vec<Exercise> {
    let mut rng = rand::rng();
    lesson
        .exercises
        .into_iter()
        .map(|g| {
            let answers: Vec<String> = g
                .answers
                .into_iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
                .collect();
            let options = if g.kind.is_word_bank() {
                let mut tiles = answers.first().map(|a| tiles_of(a)).unwrap_or_default();
                tiles.extend(g.distractors.iter().flat_map(|d| tiles_of(d)));
                tiles.shuffle(&mut rng);
                tiles
            } else {
                g.options
            };
            let audio_text = Some(g.audio_text.trim().to_string()).filter(|t| !t.is_empty());
            let without_audio = g
                .kind
                .needs_audio()
                .then(|| without_audio(g.translations, &g.distractors, &mut rng))
                .flatten();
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
                without_audio,
            }
        })
        .collect()
}

/// The word-bank form of a listening or speaking exercise: its English
/// translations, and tiles from the first one plus the distractors.
fn without_audio(translations: Vec<String>, distractors: &[String], rng: &mut impl rand::Rng) -> Option<WithoutAudio> {
    let answers: Vec<String> = translations
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    let mut tiles = tiles_of(answers.first()?);
    if tiles.is_empty() {
        return None;
    }
    tiles.extend(distractors.iter().flat_map(|d| tiles_of(d)));
    tiles.shuffle(rng);
    Some(WithoutAudio { answers, tiles })
}

/// Something generated in the background and shared by every learner.
/// Its status lives in the `lessons` table under `key()`.
#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    Lesson {
        unit_id: String,
        index: u32,
    },
    /// A pool of questions on a whole unit, sampled for skip tests.
    UnitTest {
        unit_id: String,
    },
    Story {
        unit_id: String,
    },
}

impl Job {
    pub fn key(&self) -> String {
        match self {
            Job::Lesson { unit_id, index } => lesson_key(unit_id, *index),
            Job::UnitTest { unit_id } => format!("{unit_id}:test"),
            Job::Story { unit_id } => format!("{unit_id}:story"),
        }
    }

    pub fn from_key(key: &str) -> Option<Job> {
        let (unit_id, rest) = key.rsplit_once(':')?;
        let unit_id = unit_id.to_string();
        Some(match rest {
            "test" => Job::UnitTest { unit_id },
            "story" => Job::Story { unit_id },
            n => Job::Lesson {
                unit_id,
                index: n.parse().ok()?,
            },
        })
    }

    pub fn unit_id(&self) -> &str {
        match self {
            Job::Lesson { unit_id, .. } | Job::UnitTest { unit_id } | Job::Story { unit_id } => unit_id,
        }
    }

    fn purpose(&self) -> &'static str {
        match self {
            Job::Lesson { .. } => "lesson",
            Job::UnitTest { .. } => "skip_test",
            Job::Story { .. } => "story",
        }
    }
}

/// The language of a unit, from its ID prefix ("es-a1-01").
pub fn unit_lang(unit_id: &str) -> Option<Lang> {
    unit_id.split('-').next()?.parse().ok()
}

async fn generate(state: &AppState, lang: Lang, job: &Job, user_id: Option<i64>) -> anyhow::Result<()> {
    let course = state.courses.get(&lang).context("no course for language")?;
    let unit = course.unit(job.unit_id()).context("unknown unit")?;
    match job {
        Job::Lesson { index, .. } => {
            let new_words = unit.lesson_words(*index);
            let allowed = allowed_ids(course, unit, unit.earlier_words(*index).iter().chain(new_words));
            let exercises = generate_exercises(
                state,
                lang,
                job,
                user_id,
                &allowed,
                new_words,
                MIN_EXERCISES,
                |errors| lesson_prompt(course, unit, *index, errors),
            )
            .await?;
            store_exercises(state, lang, &job.key(), &exercises).await
        }
        Job::UnitTest { .. } => {
            let allowed = allowed_ids(course, unit, unit.words.iter());
            let exercises =
                generate_exercises(state, lang, job, user_id, &allowed, &[], MIN_TEST_EXERCISES, |errors| {
                    unit_test_prompt(course, unit, errors)
                })
                .await?;
            store_exercises(state, lang, &job.key(), &exercises).await
        }
        Job::Story { .. } => generate_story(state, course, unit, job, user_id).await,
    }
}

/// Word IDs an exercise may be tagged with: earlier units plus `current`.
fn allowed_ids<'a>(course: &'a Course, unit: &Unit, current: impl Iterator<Item = &'a Word>) -> HashSet<String> {
    course
        .units
        .iter()
        .take_while(|u| u.id != unit.id)
        .flat_map(|u| u.words.iter())
        .chain(current)
        .map(|w| w.id.clone())
        .collect()
}

/// Ask the model for exercises until a reply validates (3 attempts), then voice them.
#[allow(clippy::too_many_arguments)]
async fn generate_exercises(
    state: &AppState,
    lang: Lang,
    job: &Job,
    user_id: Option<i64>,
    allowed: &HashSet<String>,
    must_cover: &[Word],
    min: usize,
    prompt: impl Fn(&[String]) -> String,
) -> anyhow::Result<Vec<Exercise>> {
    let llm = llm::require(&state.llm)?;
    let key = job.key();
    let mut errors: Vec<String> = Vec::new();
    let mut exercises = None;
    for attempt in 1..=3 {
        let raw: serde_json::Value = match llm
            .structured(Request {
                purpose: job.purpose(),
                user_id,
                effort: &state.cfg.lesson_effort,
                system: &system_prompt(lang),
                prompt: prompt(&errors),
                schema: lesson_schema(),
                max_tokens: 16000,
            })
            .await
        {
            Ok(r) => r,
            Err(e) if attempt < 3 => {
                tracing::warn!("{key} attempt {attempt} failed: {e:#}");
                errors = vec![format!("{e:#}")];
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut reply: GenLesson = match serde_json::from_value(raw.clone()) {
            Ok(r) => r,
            Err(e) => {
                errors = vec![format!("reply didn't match the schema: {e}")];
                tracing::warn!("{key} attempt {attempt}: {e}; raw: {raw}");
                continue;
            }
        };
        let (problems, dropped) = validate(&mut reply, must_cover, min);
        errors = problems;
        if !dropped.is_empty() {
            tracing::warn!(
                "{key} attempt {attempt} dropped {} exercises: {}",
                dropped.len(),
                dropped.join("; ")
            );
        }
        if errors.is_empty() {
            exercises = Some(build_exercises(reply, lang, allowed));
            break;
        }
        tracing::debug!("{key} attempt {attempt} raw reply: {raw}");
        tracing::warn!("{key} attempt {attempt} rejected: {}", errors.join("; "));
    }
    let Some(mut exercises) = exercises else {
        bail!("generated content failed validation 3 times: {}", errors.join("; "));
    };
    for ex in exercises.iter_mut() {
        if let Some(text) = ex.audio_text.clone() {
            ex.audio = voice(state, lang, &text).await;
        }
    }
    Ok(exercises)
}

/// Piper audio for a sentence, if a voice is configured.
async fn voice(state: &AppState, lang: Lang, text: &str) -> Option<String> {
    let tts = state.tts.as_ref().filter(|t| t.has_voice(lang))?;
    match tts.synthesize(lang, text).await {
        Ok(id) => Some(id),
        Err(e) => {
            tracing::warn!("audio for \"{text}\" failed: {e:#}");
            None
        }
    }
}

async fn store_exercises(state: &AppState, lang: Lang, key: &str, exercises: &[Exercise]) -> anyhow::Result<()> {
    let now = now_ms();
    let mut tx = state.db.begin().await?;
    mark_ready(&mut tx, lang, key, now).await?;
    for (pos, ex) in exercises.iter().enumerate() {
        insert_exercise(&mut tx, key, pos as i64, ex, now).await?;
    }
    tx.commit().await?;
    tracing::info!(key, exercises = exercises.len(), "content ready");
    Ok(())
}

/// Mark a job's content ready. Call it first in the transaction that stores
/// the content, so that neither is ever saved without the other.
///
/// Content replaces whatever its key had before. If the `lessons` row has gone
/// missing it is put back rather than wasting what was generated, but if
/// another process has already finished this key, this fails and the
/// transaction must be rolled back.
async fn mark_ready(tx: &mut sqlx::SqliteConnection, lang: Lang, key: &str, now: i64) -> anyhow::Result<()> {
    let res = sqlx::query(
        "INSERT INTO lessons (key, lang, status, error, updated_at) VALUES (?, ?, 'ready', NULL, ?)
         ON CONFLICT(key) DO UPDATE SET status = 'ready', error = NULL, updated_at = excluded.updated_at
         WHERE lessons.status = 'generating'",
    )
    .bind(key)
    .bind(lang.code())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        bail!("{key} is no longer being generated; its new content was not stored");
    }
    sqlx::query("UPDATE exercises SET deleted = 1 WHERE lesson_key = ? AND deleted = 0")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Stories

#[derive(Deserialize, Debug)]
struct GenStory {
    title: String,
    title_en: String,
    lines: Vec<GenLine>,
    questions: Vec<GenQuestion>,
}

#[derive(Deserialize, Debug)]
struct GenLine {
    speaker: String,
    text: String,
    en: String,
}

#[derive(Deserialize, Debug)]
struct GenQuestion {
    question: String,
    options: Vec<String>,
    answer: String,
}

fn story_schema() -> serde_json::Value {
    let strings = json!({"type": "array", "items": {"type": "string"}});
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "title_en", "lines", "questions"],
        "properties": {
            "title": {"type": "string"},
            "title_en": {"type": "string"},
            "lines": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["speaker", "text", "en"],
                    "properties": {"speaker": {"type": "string"}, "text": {"type": "string"}, "en": {"type": "string"}}
                }
            },
            "questions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["question", "options", "answer"],
                    "properties": {"question": {"type": "string"}, "options": strings, "answer": {"type": "string"}}
                }
            }
        }
    })
}

fn story_prompt(course: &Course, unit: &Unit, previous_errors: &[String]) -> String {
    let known = known_words(course, unit, &[]);
    let p = format!(
        "Write the story for unit {unit_index} \"{title}\" (CEFR {level}). The learner has finished the unit's lessons.\n\
         Unit topic: {topic}\n\
         Grammar of this unit: {grammar}\n\n\
         Words of this unit (use as many as fit naturally):\n{unit_words}\n\n\
         Words from earlier units (you may use them):\n{known}\n\n\
         {vocab}\n\n\
         The story is a short scene of 8 to 12 lines: mostly dialogue between two or three characters with common \
         first names, set in an everyday situation that fits the topic, with a small twist or a funny moment so it is \
         pleasant to read. A line may be narration, with speaker \"\". Keep each line to one or two short sentences.\n\
         - title: a short title in the target language; title_en: its English translation.\n\
         - lines: speaker (first name or \"\"), text (in the target language), en (a natural English translation).\n\
         - questions: 4 comprehension questions in English about what happens in the story (not vocabulary drills), \
         each with 3 short English options; answer is the correct option copied exactly from options.",
        unit_index = unit.index,
        title = unit.title,
        level = unit.level,
        topic = unit.topic,
        grammar = unit.grammar.join("; "),
        unit_words = word_list(&unit.words),
        known = if known.is_empty() {
            "(none; this is the first unit)".to_string()
        } else {
            word_list(&known)
        },
        vocab = vocabulary_rule(course.lang),
    );
    with_errors(p, previous_errors)
}

fn story_problems(story: &GenStory) -> Vec<String> {
    let mut errors = Vec::new();
    if story.title.trim().is_empty() {
        errors.push("the title is empty".into());
    }
    if !(6..=16).contains(&story.lines.len()) {
        errors.push(format!("the story has {} lines; write 8 to 12", story.lines.len()));
    }
    for (i, l) in story.lines.iter().enumerate() {
        if l.text.trim().is_empty() || l.en.trim().is_empty() {
            errors.push(format!("line {} has an empty text or translation", i + 1));
        } else if looks_english(&l.text) {
            errors.push(format!(
                "line {} (\"{}\") looks like English but must be in the target language",
                i + 1,
                l.text
            ));
        }
    }
    let good = story
        .questions
        .iter()
        .filter(|q| !q.question.trim().is_empty() && q.options.len() >= 3 && q.options.contains(&q.answer))
        .count();
    if good < 3 {
        errors.push(format!(
            "only {good} usable questions; each needs a question, 3 options and an answer copied exactly from the options"
        ));
    }
    errors
}

async fn generate_story(
    state: &AppState,
    course: &Course,
    unit: &Unit,
    job: &Job,
    user_id: Option<i64>,
) -> anyhow::Result<()> {
    let llm = llm::require(&state.llm)?;
    let lang = course.lang;
    let key = job.key();
    let mut errors: Vec<String> = Vec::new();
    let mut story = None;
    for attempt in 1..=3 {
        let raw: serde_json::Value = match llm
            .structured(Request {
                purpose: job.purpose(),
                user_id,
                effort: &state.cfg.lesson_effort,
                system: &system_prompt(lang),
                prompt: story_prompt(course, unit, &errors),
                schema: story_schema(),
                max_tokens: 16000,
            })
            .await
        {
            Ok(r) => r,
            Err(e) if attempt < 3 => {
                tracing::warn!("{key} attempt {attempt} failed: {e:#}");
                errors = vec![format!("{e:#}")];
                continue;
            }
            Err(e) => return Err(e),
        };
        let reply: GenStory = match serde_json::from_value(raw.clone()) {
            Ok(r) => r,
            Err(e) => {
                errors = vec![format!("reply didn't match the schema: {e}")];
                continue;
            }
        };
        errors = story_problems(&reply);
        if errors.is_empty() {
            story = Some(reply);
            break;
        }
        tracing::warn!("{key} attempt {attempt} rejected: {}", errors.join("; "));
    }
    let Some(g) = story else {
        bail!("generated story failed validation 3 times: {}", errors.join("; "));
    };

    let mut lines = Vec::new();
    for l in g.lines {
        let text = l.text.trim().to_string();
        let audio = voice(state, lang, &text).await;
        lines.push(StoryLine {
            speaker: l.speaker.trim().to_string(),
            text,
            en: l.en.trim().to_string(),
            audio,
        });
    }
    let questions: Vec<Exercise> = g
        .questions
        .into_iter()
        .filter(|q| !q.question.trim().is_empty() && q.options.len() >= 3 && q.options.contains(&q.answer))
        .map(|q| Exercise {
            id: uuid::Uuid::new_v4().simple().to_string(),
            lang,
            kind: Kind::MultipleChoice,
            prompt: q.question.trim().to_string(),
            audio_text: None,
            audio: None,
            answers: vec![q.answer],
            options: q.options,
            pairs: vec![],
            word_ids: vec![],
            without_audio: None,
        })
        .collect();
    let stored = StoredStory {
        title: g.title.trim().to_string(),
        title_en: g.title_en.trim().to_string(),
        lines,
    };

    let now = now_ms();
    let mut tx = state.db.begin().await?;
    mark_ready(&mut tx, lang, &key, now).await?;
    sqlx::query(
        "INSERT INTO stories (unit_id, lang, data, created_at) VALUES (?, ?, ?, ?)
         ON CONFLICT(unit_id) DO UPDATE SET data = excluded.data, created_at = excluded.created_at",
    )
    .bind(&unit.id)
    .bind(lang.code())
    .bind(serde_json::to_string(&stored)?)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    for (pos, ex) in questions.iter().enumerate() {
        insert_exercise(&mut tx, &key, pos as i64, ex, now).await?;
    }
    tx.commit().await?;
    tracing::info!(key, "story ready");
    Ok(())
}

/// The part of a story kept in the `stories` table (questions are exercises).
#[derive(Serialize, Deserialize)]
struct StoredStory {
    title: String,
    title_en: String,
    lines: Vec<StoryLine>,
}

/// A unit's story for one learner, if it has been generated.
pub async fn story_content(state: &AppState, user_id: i64, unit_id: &str) -> anyhow::Result<Option<Story>> {
    let Some(lang) = unit_lang(unit_id) else {
        return Ok(None);
    };
    let row: Option<(String,)> = sqlx::query_as("SELECT data FROM stories WHERE unit_id = ?")
        .bind(unit_id)
        .fetch_optional(&state.db)
        .await?;
    let Some((data,)) = row else { return Ok(None) };
    let stored: StoredStory = serde_json::from_str(&data)?;
    let hidden = hidden_for(state, user_id).await?;
    let questions = match lesson_content(
        state,
        &Job::Story {
            unit_id: unit_id.into(),
        }
        .key(),
    )
    .await?
    {
        LessonStatus::Ready(q) => q.into_iter().filter(|e| usable(e, &hidden)).collect(),
        _ => vec![],
    };
    Ok(Some(Story {
        unit_id: unit_id.to_string(),
        lang,
        title: stored.title,
        title_en: stored.title_en,
        lines: stored.lines,
        questions,
    }))
}

// ---------------------------------------------------------------------------
// Translations for listening exercises generated before they had them

#[derive(Deserialize)]
struct GenTranslations {
    items: Vec<GenTranslation>,
}

#[derive(Deserialize)]
struct GenTranslation {
    id: String,
    translations: Vec<String>,
    distractors: Vec<String>,
}

/// How many sentences go into one request.
const TRANSLATE_BATCH: usize = 40;

/// Give listen_type and listen_repeat exercises that have no English
/// translation one, so they can be done as a word bank. Runs in the
/// background at startup; anything left over is tried on the next start.
pub async fn translate_listening(state: AppState) {
    if state.llm.is_none() {
        return;
    }
    if let Err(e) = translate_listening_inner(&state).await {
        tracing::warn!("translating listening exercises failed: {e:#}");
    }
}

async fn translate_listening_inner(state: &AppState) -> anyhow::Result<()> {
    let llm = llm::require(&state.llm)?;
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT data FROM exercises WHERE deleted = 0 \
         AND json_extract(data, '$.kind') IN ('listen_type', 'listen_repeat') \
         AND json_extract(data, '$.without_audio') IS NULL",
    )
    .fetch_all(&state.db)
    .await?;
    let todo: Vec<Exercise> = rows
        .into_iter()
        .filter_map(|(data,)| serde_json::from_str::<Exercise>(&data).ok())
        .filter(|e| e.audio_text.as_deref().is_some_and(|t| !t.trim().is_empty()))
        .collect();
    if todo.is_empty() {
        return Ok(());
    }
    tracing::info!("translating {} listening exercises", todo.len());
    let strings = json!({"type": "array", "items": {"type": "string"}});
    let schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["items"],
        "properties": {"items": {"type": "array", "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "translations", "distractors"],
            "properties": {"id": {"type": "string"}, "translations": strings, "distractors": strings}
        }}}
    });
    let system = "You translate short Latin American Spanish and France French sentences into English for a \
        language-learning app. Reply only with JSON matching the schema.";
    let mut done = 0;
    for batch in todo.chunks(TRANSLATE_BATCH) {
        // Replies sometimes leave sentences out; ask again for those.
        let mut left: Vec<&Exercise> = batch.iter().collect();
        for attempt in 1..=3 {
            let list = left
                .iter()
                .map(|e| {
                    let text = e.audio_text.as_deref().unwrap_or_default();
                    json!({"id": e.id, "language": e.lang.name(), "sentence": text}).to_string()
                })
                .collect::<Vec<_>>()
                .join("\n");
            let prompt = format!(
                "Translate each of these {n} sentences into English, one item per sentence ({n} items).\n\
                 For each, give:\n\
                 - id: the sentence's id, copied exactly.\n\
                 - translations: every reasonable correct English translation, most natural first, with normal \
                 capitalisation and punctuation. Include variants a learner might build, such as contractions and \
                 full forms (I'm / I am) and both readings when 'you' or a pronoun is ambiguous.\n\
                 - distractors: 3-4 plausible wrong English words that are not in the first translation.\n\n{list}",
                n = left.len()
            );
            let reply: GenTranslations = llm
                .structured(Request {
                    purpose: "translate",
                    user_id: None,
                    effort: &state.cfg.lesson_effort,
                    system,
                    prompt,
                    schema: schema.clone(),
                    max_tokens: 16000,
                })
                .await?;
            let mut by_id: HashMap<String, GenTranslation> =
                reply.items.into_iter().map(|t| (t.id.clone(), t)).collect();
            let mut missing = Vec::new();
            for ex in left {
                let w = by_id
                    .remove(&ex.id)
                    .and_then(|t| without_audio(t.translations, &t.distractors, &mut rand::rng()));
                let Some(w) = w else {
                    missing.push(ex);
                    continue;
                };
                // Update only the new field, in case the exercise was edited meanwhile.
                sqlx::query(
                    "UPDATE exercises SET data = json_set(data, '$.without_audio', json(?)) \
                     WHERE id = ? AND json_extract(data, '$.without_audio') IS NULL",
                )
                .bind(serde_json::to_string(&w)?)
                .bind(&ex.id)
                .execute(&state.db)
                .await?;
                done += 1;
            }
            left = missing;
            if left.is_empty() {
                break;
            }
            tracing::warn!("translation attempt {attempt} left out {} sentences", left.len());
        }
    }
    tracing::info!("translated {done} listening exercises");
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
    sqlx::query("DELETE FROM exercise_words WHERE exercise_id = ?")
        .bind(&ex.id)
        .execute(&mut *tx)
        .await?;
    for w in ex.word_ids.iter().collect::<HashSet<_>>() {
        sqlx::query("INSERT INTO exercise_words (exercise_id, word_id) VALUES (?, ?)")
            .bind(&ex.id)
            .bind(w)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// A job's entry in `AppState::inflight`, removed when this is dropped: on any
/// return, when a future holding it is cancelled, and on a panic.
struct Claim {
    inflight: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Claim {
    /// None if the job is already underway.
    fn take(state: &AppState, key: &str) -> Option<Claim> {
        let inflight = state.inflight.clone();
        let new = lock(&inflight).insert(key.to_string());
        new.then(|| Claim {
            inflight,
            key: key.to_string(),
        })
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        lock(&self.inflight).remove(&self.key);
    }
}

fn lock(inflight: &Mutex<HashSet<String>>) -> MutexGuard<'_, HashSet<String>> {
    // A set of keys is never left half-changed, so a poisoned lock is fine.
    inflight.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start a generation job in the background unless it is ready or underway.
/// A job that failed is only retried when `retry_failed` is set (an explicit
/// retry by the learner or a regenerate by the admin), never by prefetch.
pub async fn request_generation(
    state: &AppState,
    lang: Lang,
    job: Job,
    user_id: Option<i64>,
    retry_failed: bool,
) -> anyhow::Result<()> {
    if state.llm.is_none() {
        return Ok(());
    }
    let Some(claim) = Claim::take(state, &job.key()) else {
        return Ok(());
    };
    // In a task of its own, because this future is dropped if the client
    // disconnects: stopping between marking the lesson as generating and
    // starting the job would leave it generating for good.
    let start = start_job(state.clone(), claim, lang, job, user_id, retry_failed);
    tokio::spawn(start).await.context("starting a generation job")?
}

async fn start_job(
    state: AppState,
    claim: Claim,
    lang: Lang,
    job: Job,
    user_id: Option<i64>,
    retry_failed: bool,
) -> anyhow::Result<()> {
    let status: Option<String> = sqlx::query_scalar("SELECT status FROM lessons WHERE key = ?")
        .bind(&claim.key)
        .fetch_optional(&state.db)
        .await?;
    if status.as_deref() == Some("ready") || (status.as_deref() == Some("failed") && !retry_failed) {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO lessons (key, lang, status, error, updated_at) VALUES (?, ?, 'generating', NULL, ?)
         ON CONFLICT(key) DO UPDATE SET status = 'generating', error = NULL, updated_at = excluded.updated_at",
    )
    .bind(&claim.key)
    .bind(lang.code())
    .bind(now_ms())
    .execute(&state.db)
    .await?;
    tokio::spawn(run_job(state, claim, lang, job, user_id));
    Ok(())
}

async fn run_job(state: AppState, claim: Claim, lang: Lang, job: Job, user_id: Option<i64>) {
    let key = &claim.key;
    let _permit = state.gen_permits.clone().acquire_owned().await;
    tracing::info!(key, "generating");
    // In a task of its own, so that a panic is reported here as an error.
    let work = {
        let state = state.clone();
        tokio::spawn(async move { generate(&state, lang, &job, user_id).await })
    };
    let result = work.await.unwrap_or_else(|e| {
        tracing::error!(key, "generation job crashed: {e}");
        Err(anyhow!("the generation job crashed"))
    });
    if let Err(e) = result {
        tracing::error!(key, "generation failed: {e:#}");
        let marked = sqlx::query(
            "UPDATE lessons SET status = 'failed', error = ?, updated_at = ?
             WHERE key = ? AND status = 'generating'",
        )
        .bind(format!("{e:#}"))
        .bind(now_ms())
        .bind(key)
        .execute(&state.db)
        .await;
        if let Err(e) = marked {
            tracing::error!(key, "marking the generation as failed: {e}");
        }
    }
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
    let row: Option<(String, Option<String>)> = sqlx::query_as("SELECT status, error FROM lessons WHERE key = ?")
        .bind(key)
        .fetch_optional(&state.db)
        .await?;
    Ok(match row {
        None => LessonStatus::Missing,
        Some((s, _)) if s == "generating" => LessonStatus::Generating,
        Some((s, e)) if s == "failed" => LessonStatus::Failed(e.unwrap_or_default()),
        Some(_) => {
            let rows: Vec<(String,)> =
                sqlx::query_as("SELECT data FROM exercises WHERE lesson_key = ? AND deleted = 0 ORDER BY position")
                    .bind(key)
                    .fetch_all(&state.db)
                    .await?;
            LessonStatus::Ready(
                rows.into_iter()
                    .filter_map(|(d,)| serde_json::from_str(&d).ok())
                    .collect(),
            )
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

/// A random shared exercise practising `word_id` that passes `ok`, from the
/// per-word pool. Match-pairs and listen-and-repeat are left out of review.
async fn pick_for_word(
    state: &AppState,
    lang: Lang,
    word_id: &str,
    ok: impl Fn(&Exercise) -> bool,
) -> anyhow::Result<Option<Exercise>> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT e.data FROM exercise_words w JOIN exercises e ON e.id = w.exercise_id
         WHERE w.word_id = ? AND e.lang = ? AND e.deleted = 0 ORDER BY random() LIMIT 8",
    )
    .bind(word_id)
    .bind(lang.code())
    .fetch_all(&state.db)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(d,)| serde_json::from_str::<Exercise>(&d).ok())
        .find(|e| !matches!(e.kind, Kind::MatchPairs | Kind::ListenRepeat) && ok(e)))
}

/// How many exercises a practice session has.
const PRACTICE_SIZE: usize = 12;

/// A practice session: due words first, then the least-known of the rest.
pub async fn practice(state: &AppState, user_id: i64, lang: Lang) -> anyhow::Result<Lesson> {
    let events = crate::handlers::load_events(&state.db, user_id).await?;
    let cards = srs::cards(&events);
    let prefix = format!("{}.", lang.code());
    let mut words: Vec<String> = srs::due_words(&cards, now_ms())
        .into_iter()
        .filter(|w| w.starts_with(&prefix))
        .collect();
    let mut rest: Vec<(&String, f64)> = cards
        .iter()
        .filter(|(w, _)| w.starts_with(&prefix) && !words.contains(w))
        .map(|(w, c)| (w, c.stability))
        .collect();
    rest.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(b.0)));
    words.extend(rest.into_iter().map(|(w, _)| w.clone()));

    let hidden = hidden_for(state, user_id).await?;
    let mut exercises: Vec<Exercise> = Vec::new();
    for word_id in words {
        if exercises.len() >= PRACTICE_SIZE {
            break;
        }
        let chosen: HashSet<String> = exercises.iter().map(|e| e.id.clone()).collect();
        if let Some(ex) =
            pick_for_word(state, lang, &word_id, |e| usable(e, &hidden) && !chosen.contains(&e.id)).await?
        {
            exercises.push(ex);
        }
    }
    crate::disputes::add_own_answers(&state.db, user_id, &mut exercises).await?;
    let review_count = exercises.len() as u32;
    Ok(Lesson {
        unit_id: "practice".into(),
        lesson_index: 0,
        exercises,
        review_count,
    })
}

/// Where each unit's skip-test question pool stands.
pub enum PoolStatus {
    Ready(Vec<Vec<Exercise>>),
    Generating { ready: u32, total: u32 },
    Failed(String),
}

/// The question pools for `units`, starting generation of any that are missing.
pub async fn unit_test_pools(
    state: &AppState,
    user_id: i64,
    lang: Lang,
    units: &[&Unit],
    retry: bool,
) -> anyhow::Result<PoolStatus> {
    let hidden = hidden_for(state, user_id).await?;
    let mut pools = Vec::new();
    let mut ready = 0;
    for unit in units {
        let job = Job::UnitTest {
            unit_id: unit.id.clone(),
        };
        match lesson_content(state, &job.key()).await? {
            LessonStatus::Ready(exs) => {
                ready += 1;
                pools.push(exs.into_iter().filter(|e| usable(e, &hidden)).collect());
            }
            LessonStatus::Generating => {}
            LessonStatus::Failed(error) if !retry => return Ok(PoolStatus::Failed(error)),
            LessonStatus::Failed(_) | LessonStatus::Missing => {
                if state.llm.is_none() {
                    return Ok(PoolStatus::Failed(
                        "The server has no Claude API key configured.".into(),
                    ));
                }
                request_generation(state, lang, job, Some(user_id), true).await?;
            }
        }
    }
    let total = units.len() as u32;
    Ok(if ready == total {
        PoolStatus::Ready(pools)
    } else {
        PoolStatus::Generating { ready, total }
    })
}

/// Pick a skip test from the unit pools: about 4 per unit, at most 30, in unit order.
pub fn sample_skip_test(pools: Vec<Vec<Exercise>>) -> Vec<Exercise> {
    use lingo_core::api::{SKIP_MAX_QUESTIONS, SKIP_QUESTIONS_PER_UNIT};
    let per_unit = (SKIP_MAX_QUESTIONS / pools.len().max(1)).clamp(1, SKIP_QUESTIONS_PER_UNIT);
    let mut rng = rand::rng();
    let mut out = Vec::new();
    for mut pool in pools {
        pool.shuffle(&mut rng);
        out.extend(pool.into_iter().take(per_unit));
    }
    out.truncate(SKIP_MAX_QUESTIONS);
    out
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
        let pick = pick_for_word(state, lang, &word_id, |e| {
            usable(e, &hidden) && !in_lesson.contains(&e.id) && !chosen.contains(&e.id)
        })
        .await?;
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
    crate::disputes::add_own_answers(&state.db, user_id, &mut exercises).await?;
    Ok(Lesson {
        unit_id: unit.id.clone(),
        lesson_index: index,
        exercises,
        review_count,
    })
}

/// Throw away generated content (a lesson, a unit's test pool or its story)
/// and generate it again. If it is being generated right now, that job's
/// content is new anyway: its `lessons` row is left for it, and no second job
/// is started.
pub async fn regenerate(state: &AppState, key: &str, user_id: Option<i64>) -> anyhow::Result<()> {
    let job = Job::from_key(key).context("bad content key")?;
    let lang = unit_lang(job.unit_id()).context("bad unit id")?;
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE reports SET resolved = 1 WHERE exercise_id IN (SELECT id FROM exercises WHERE lesson_key = ?)")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE exercises SET deleted = 1 WHERE lesson_key = ?")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    if let Job::Story { unit_id } = &job {
        sqlx::query("DELETE FROM stories WHERE unit_id = ?")
            .bind(unit_id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM lessons WHERE key = ? AND status != 'generating'")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    request_generation(state, lang, job, user_id, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_keys_round_trip() {
        for job in [
            Job::Lesson {
                unit_id: "es-a1-01".into(),
                index: 3,
            },
            Job::UnitTest {
                unit_id: "fr-a2-04".into(),
            },
            Job::Story {
                unit_id: "es-b1-10".into(),
            },
        ] {
            assert_eq!(Job::from_key(&job.key()), Some(job.clone()));
        }
        assert_eq!(unit_lang("fr-a1-01"), Some(Lang::Fr));
        assert_eq!(Job::from_key("nonsense"), None);
    }

    fn ex(id: &str) -> Exercise {
        Exercise {
            id: id.into(),
            lang: Lang::Es,
            kind: Kind::MultipleChoice,
            prompt: String::new(),
            audio_text: None,
            audio: None,
            answers: vec![],
            options: vec![],
            pairs: vec![],
            word_ids: vec![],
            without_audio: None,
        }
    }

    #[test]
    fn skip_test_sampling() {
        let pool = |u: &str| (0..12).map(|i| ex(&format!("{u}{i}"))).collect::<Vec<_>>();
        // Two units: 4 each, first unit's questions first.
        let t = sample_skip_test(vec![pool("a"), pool("b")]);
        assert_eq!(t.len(), 8);
        assert!(t[..4].iter().all(|e| e.id.starts_with('a')));
        // Twelve units: capped at 30, at least 2 from each.
        let t = sample_skip_test((0..12).map(|u| pool(&format!("u{u}-"))).collect());
        assert_eq!(t.len(), 24);
        let t = sample_skip_test((0..40).map(|u| pool(&format!("u{u}-"))).collect());
        assert_eq!(t.len(), 30);
    }

    #[test]
    fn story_validation() {
        let line = |t: &str| GenLine {
            speaker: "Ana".into(),
            text: t.into(),
            en: "x".into(),
        };
        let q = GenQuestion {
            question: "Who?".into(),
            options: vec!["A".into(), "B".into(), "C".into()],
            answer: "A".into(),
        };
        let mut story = GenStory {
            title: "Hola".into(),
            title_en: "Hello".into(),
            lines: (0..8).map(|_| line("¿Cómo estás?")).collect(),
            questions: (0..4)
                .map(|_| GenQuestion {
                    question: q.question.clone(),
                    options: q.options.clone(),
                    answer: q.answer.clone(),
                })
                .collect(),
        };
        assert!(story_problems(&story).is_empty());
        story.lines[2] = line("I am fine and you are my friend");
        story.questions[0].answer = "D".into();
        story.questions[1].options.truncate(2);
        let errors = story_problems(&story);
        assert_eq!(errors.len(), 2, "{errors:?}");
    }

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
            translations: vec!["Hello.".into()],
            pairs: vec![],
            word_ids: words.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn word(id: &str) -> Word {
        Word {
            id: id.into(),
            text: id.into(),
            en: id.into(),
            pos: String::new(),
        }
    }

    #[test]
    fn broken_exercises_are_dropped_not_fatal() {
        let mut exercises: Vec<_> = (0..9)
            .map(|_| mk(Kind::TranslateToTarget, &["Hola."], &["es.hola"]))
            .collect();
        exercises.push(mk(Kind::MultipleChoice, &[], &["es.hola"]));
        let mut lesson = GenLesson { exercises };
        let (errors, dropped) = validate(&mut lesson, &[word("es.hola")], MIN_EXERCISES);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(dropped.len(), 1);
        assert_eq!(lesson.exercises.len(), 9);
    }

    #[test]
    fn too_few_or_missing_words_rejects_lesson() {
        let mut lesson = GenLesson {
            exercises: vec![mk(Kind::TranslateToTarget, &["Hola."], &["es.hola"])],
        };
        let (errors, _) = validate(&mut lesson, &[word("es.hola"), word("es.adios")], MIN_EXERCISES);
        assert_eq!(errors.len(), 2, "{errors:?}");
    }

    #[test]
    fn listening_needs_a_translation() {
        let mut ex = mk(Kind::ListenType, &["Hola."], &["es.hola"]);
        assert!(exercise_problems(&ex).is_empty());
        ex.translations = vec![" ".into()];
        assert_eq!(exercise_problems(&ex).len(), 1);

        let w = without_audio(
            vec![" I'm hungry. ".into(), "I am hungry.".into()],
            &["cold".into(), "".into()],
            &mut rand::rng(),
        )
        .unwrap();
        assert_eq!(w.answers, ["I'm hungry.", "I am hungry."]);
        let mut tiles = w.tiles.clone();
        tiles.sort();
        assert_eq!(tiles, ["cold", "hungry", "i'm"]);
        assert!(without_audio(vec![], &[], &mut rand::rng()).is_none());
    }

    #[test]
    fn schema_kinds_match_core() {
        let s = lesson_schema();
        let kinds = &s["properties"]["exercises"]["items"]["properties"]["kind"]["enum"];
        assert_eq!(kinds.as_array().map(Vec::len), Some(Kind::ALL.len()));
    }
}
