//! The exercise player, used for lessons (/lesson/:unit_id/:index),
//! practice sessions (/practice) and skip tests (/skip/:unit_id).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params_map};
use lingo_core::Lang;
use lingo_core::api::{
    DisputeReq, DisputeResp, LessonResp, ReportReason, ReportReq, SKIP_PASS_PERCENT, SkipTestResp, SpeakResp,
    skip_test_passed,
};
use lingo_core::events::{EventKind, SkippedUnit, WordResult};
use lingo_core::exercise::{Exercise, Kind, Lesson, Pair};
use lingo_core::matching::{Verdict, check, check_tiles, tiles_of};
use lingo_core::outline::Course;
use lingo_core::progress::{Progress, XP_PRACTICE, XP_SKIP_TEST, combo_bonus, lesson_xp};
use lingo_core::speech::SpeechScore;
use wasm_bindgen::JsCast;

use super::home::{LessonState, Loading, course_path, lesson_state};
use crate::icons::{Bolt, Close, Flag, Flame, Mic, Speaker, Stop};
use crate::store::{Off, Sense};
use crate::{api, store, sync, util};

const POLL_MS: i32 = 3000;

#[component]
pub fn LessonRoute() -> impl IntoView {
    let params = use_params_map();
    let key = Memo::new(move |_| {
        let p = params.get();
        (
            p.get("unit_id").unwrap_or_default(),
            p.get("index").and_then(|s| s.parse::<u32>().ok()),
        )
    });
    move || match key.get() {
        (unit_id, Some(index)) if !unit_id.is_empty() => {
            let target = Target::Lesson { unit_id, index };
            view! { <PlayerPage target/> }.into_any()
        }
        _ => view! { <Message text="This lesson doesn't exist."/> }.into_any(),
    }
}

#[component]
pub fn PracticeRoute() -> impl IntoView {
    view! { <PlayerPage target=Target::Practice/> }
}

#[component]
pub fn SkipRoute() -> impl IntoView {
    let params = use_params_map();
    let unit_id = Memo::new(move |_| params.get().get("unit_id").unwrap_or_default());
    move || {
        let target = Target::SkipTest { unit_id: unit_id.get() };
        view! { <PlayerPage target/> }
    }
}

#[component]
pub fn Message(#[prop(into)] text: String) -> impl IntoView {
    view! {
        <div class="center-block">
            <p>{text}</p>
            <A href="/" attr:class="btn">"Back to the course"</A>
        </div>
    }
}

/// What the player was asked to play.
#[derive(Clone, PartialEq)]
enum Target {
    Lesson { unit_id: String, index: u32 },
    Practice,
    SkipTest { unit_id: String },
}

impl Target {
    fn noun(&self) -> &'static str {
        match self {
            Target::Lesson { .. } => "lesson",
            Target::Practice => "practice session",
            Target::SkipTest { .. } => "test",
        }
    }
}

/// How a loaded session is scored and saved.
#[derive(Clone)]
enum Mode {
    Lesson {
        unit_id: String,
        index: u32,
        repeat: bool,
    },
    Practice,
    SkipTest {
        units: Vec<SkippedUnit>,
        words: Vec<String>,
    },
}

/// Everything needed to play.
#[derive(Clone)]
struct Ready {
    exercises: Vec<Exercise>,
    mode: Mode,
    before: Progress,
}

#[derive(Clone)]
pub enum Load<T> {
    Loading,
    /// Content is being written; the text says how far along it is.
    Generating(String),
    Failed(String),
    Error(String),
    Locked(String),
    Ready(Box<T>),
}

#[component]
fn PlayerPage(target: Target) -> impl IntoView {
    let load = RwSignal::new(Load::Loading);
    let alive = Arc::new(AtomicBool::new(true));
    {
        let alive = alive.clone();
        on_cleanup(move || alive.store(false, Ordering::Relaxed));
    }
    let noun = target.noun();
    let start = Callback::new(move |retry: bool| {
        load.set(Load::Loading);
        let alive = alive.clone();
        let target = target.clone();
        spawn_local(async move {
            let result = load_target(&target, retry, &alive, load).await;
            if alive.load(Ordering::Relaxed) {
                load.set(result);
            }
        });
    });
    start.run(false);

    move || match load.get() {
        Load::Ready(ready) => view! { <Player ready=*ready restart=start/> }.into_any(),
        other => view! { <LoadState load=other noun start/> }.into_any(),
    }
}

/// Loading, generating and error screens shared by the player and stories.
#[component]
pub fn LoadState<T: 'static>(load: Load<T>, noun: &'static str, start: Callback<bool>) -> impl IntoView {
    match load {
        Load::Loading | Load::Ready(_) => view! { <Loading/> }.into_any(),
        Load::Generating(detail) => view! {
            <div class="center-block">
                <div class="spinner" aria-hidden="true"></div>
                <h2>{format!("Preparing your {noun}…")}</h2>
                <p class="muted">{detail}</p>
                <A href="/" attr:class="btn btn-ghost">"Back to the course"</A>
            </div>
        }
        .into_any(),
        Load::Failed(e) => view! {
            <div class="center-block">
                <h2>{format!("This {noun} couldn't be prepared")}</h2>
                <p class="error-text">{e}</p>
                <button class="btn btn-primary" on:click=move |_| start.run(true)>"Retry"</button>
                <A href="/" attr:class="btn btn-ghost">"Back to the course"</A>
            </div>
        }
        .into_any(),
        Load::Error(e) => view! {
            <div class="center-block">
                <p class="error-text">{e}</p>
                <button class="btn btn-primary" on:click=move |_| start.run(false)>"Try again"</button>
                <A href="/" attr:class="btn btn-ghost">"Back to the course"</A>
            </div>
        }
        .into_any(),
        Load::Locked(text) => view! { <Message text/> }.into_any(),
    }
}

const LESSON_WAIT: &str = "New lessons are written the first time someone opens them. This can take up to a minute.";

async fn load_target(target: &Target, retry: bool, alive: &AtomicBool, load: RwSignal<Load<Ready>>) -> Load<Ready> {
    let before = match sync::progress().await {
        Ok(p) => p,
        Err(e) => return Load::Error(e),
    };
    match target {
        Target::Lesson { unit_id, index } => {
            let course = match api::get::<Course>(&course_path()).await {
                Ok(c) => c,
                Err(e) => return Load::Error(e),
            };
            let state = match lesson_state(&course, &before, unit_id, *index) {
                Some(s) => s,
                None => return Load::Error("This lesson doesn't exist.".into()),
            };
            if state == LessonState::Locked {
                return Load::Locked("This lesson is still locked. Finish the lessons before it first.".into());
            }
            let mut path = format!("/api/lesson/{}/{}", api::seg(unit_id), index);
            if retry {
                path.push_str("?retry=true");
            }
            loop {
                match api::get::<LessonResp>(&path).await {
                    Ok(LessonResp::Ready { lesson }) if lesson.exercises.is_empty() => {
                        return Load::Failed("The lesson has no exercises.".into());
                    }
                    Ok(LessonResp::Ready { lesson }) => {
                        let repeat = state == LessonState::Completed;
                        let mode = Mode::Lesson {
                            unit_id: unit_id.clone(),
                            index: *index,
                            repeat,
                        };
                        return Load::Ready(Box::new(Ready {
                            exercises: lesson.exercises,
                            mode,
                            before,
                        }));
                    }
                    Ok(LessonResp::Generating) => {
                        if !wait(alive, load, LESSON_WAIT.into()).await {
                            return Load::Generating(LESSON_WAIT.into());
                        }
                        path = path.replace("?retry=true", "");
                    }
                    Ok(LessonResp::Failed { error }) => return Load::Failed(error),
                    Err(e) => return Load::Error(e),
                }
            }
        }
        Target::Practice => {
            let path = format!("/api/practice/{}", store::course_lang().code());
            match api::get::<Lesson>(&path).await {
                Ok(lesson) => Load::Ready(Box::new(Ready {
                    exercises: lesson.exercises,
                    mode: Mode::Practice,
                    before,
                })),
                Err(e) => Load::Locked(e),
            }
        }
        Target::SkipTest { unit_id } => {
            let mut path = format!("/api/skip-test/{}", api::seg(unit_id));
            if retry {
                path.push_str("?retry=true");
            }
            loop {
                match api::get::<SkipTestResp>(&path).await {
                    Ok(SkipTestResp::Ready { test }) => {
                        let mode = Mode::SkipTest {
                            units: test.units,
                            words: test.words,
                        };
                        return Load::Ready(Box::new(Ready {
                            exercises: test.exercises,
                            mode,
                            before,
                        }));
                    }
                    Ok(SkipTestResp::Generating { ready, total }) => {
                        let detail = format!(
                            "Writing test questions: {ready} of {total} {} ready. This can take a minute or two the first time.",
                            if total == 1 { "unit" } else { "units" }
                        );
                        if !wait(alive, load, detail.clone()).await {
                            return Load::Generating(detail);
                        }
                        path = path.replace("?retry=true", "");
                    }
                    Ok(SkipTestResp::Failed { error }) => return Load::Failed(error),
                    Err(e) => return Load::Locked(e),
                }
            }
        }
    }
}

/// Show the generating screen and wait before polling again.
/// Returns false when the page has been left.
async fn wait<T: Send + Sync + 'static>(alive: &AtomicBool, load: RwSignal<Load<T>>, detail: String) -> bool {
    if !alive.load(Ordering::Relaxed) {
        return false;
    }
    load.set(Load::Generating(detail));
    util::sleep_ms(POLL_MS).await;
    alive.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// Player

#[derive(Clone)]
enum Stage {
    Playing,
    Submitting,
    Done(Option<Progress>),
    /// A skip test below the pass mark: nothing is saved.
    TestFailed,
}

/// Totals derived from the first-try results.
struct Summary {
    correct: u32,
    total: u32,
    max_combo: u32,
    words: Vec<WordResult>,
}

/// (current run, longest run) of correct first tries, in answer order.
fn combo_runs(results: &[Option<bool>]) -> (u32, u32) {
    let (mut run, mut best) = (0, 0);
    for r in results.iter().flatten() {
        if *r {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    (run, best)
}

fn summarize(exercises: &[Exercise], results: &[Option<bool>]) -> Summary {
    let mut words: BTreeMap<String, bool> = BTreeMap::new();
    let (mut correct, mut total) = (0, 0);
    for (ex, r) in exercises.iter().zip(results) {
        // None: skipped (a speaking exercise the learner couldn't do).
        let Some(ok) = *r else { continue };
        total += 1;
        correct += ok as u32;
        for w in &ex.word_ids {
            let entry = words.entry(w.clone()).or_insert(true);
            *entry &= ok;
        }
    }
    Summary {
        correct,
        total,
        max_combo: combo_runs(results).1,
        words: words
            .into_iter()
            .map(|(word_id, correct)| WordResult { word_id, correct })
            .collect(),
    }
}

/// What the end screen shows.
#[derive(Clone, Default)]
struct Outcome {
    xp: u32,
    correct: u32,
    total: u32,
    note: String,
}

#[component]
fn Player(ready: Ready, restart: Callback<bool>) -> impl IntoView {
    let Ready {
        exercises,
        mode,
        before,
    } = ready;
    let n = exercises.len();
    let is_test = matches!(mode, Mode::SkipTest { .. });
    let noun = match mode {
        Mode::Lesson { .. } => "lesson",
        Mode::Practice => "practice session",
        Mode::SkipTest { .. } => "test",
    };
    let mode = StoredValue::new(mode);
    let exercises = StoredValue::new(exercises);
    // Queue of (exercise index, is retry). In lessons and practice, wrong first
    // tries come back once at the end; a test asks each question once.
    let queue = RwSignal::new((0..n).map(|i| (i, false)).collect::<Vec<_>>());
    let pos = RwSignal::new(0usize);
    // First-try correctness per exercise (None = skipped or not answered yet).
    let results = RwSignal::new(vec![None::<bool>; n]);
    // Exercises that no longer need answering (for the progress bar).
    let resolved = RwSignal::new(vec![false; n]);
    // Latest result for the exercise on screen.
    let current = RwSignal::new(None::<bool>);
    let stage = RwSignal::new(Stage::Playing);
    let event = StoredValue::new(None::<lingo_core::events::Event>);
    let outcome = StoredValue::new(Outcome::default());

    let combo = Memo::new(move |_| results.with(|r| combo_runs(r).0));
    let progress_pct = move || {
        let done = resolved.with(|r| r.iter().filter(|d| **d).count());
        done as f64 / n.max(1) as f64 * 100.0
    };

    let on_result = Callback::new(move |correct: bool| {
        let (idx, retry) = queue.with_untracked(|q| q[pos.get_untracked()]);
        current.set(Some(correct));
        if !retry {
            results.update(|r| r[idx] = Some(correct));
        }
        resolved.update(|r| r[idx] = correct || retry || is_test);
    });
    // A skipped exercise isn't scored and doesn't come back.
    let on_skip = Callback::new(move |_: ()| {
        let (idx, _) = queue.with_untracked(|q| q[pos.get_untracked()]);
        current.set(None);
        resolved.update(|r| r[idx] = true);
    });

    let submit = Callback::new(move |_: ()| {
        let Some(ev) = event.get_value() else { return };
        stage.set(Stage::Submitting);
        spawn_local(async move {
            sync::record(ev).await;
            stage.set(Stage::Done(sync::progress().await.ok()));
        });
    });

    let finish = move || {
        let s = exercises.with_value(|e| results.with_untracked(|r| summarize(e, r)));
        let (correct, total) = (s.correct, s.total);
        let (kind, out) = match mode.get_value() {
            Mode::Lesson { unit_id, index, repeat } => {
                let bonus = if repeat { 0 } else { combo_bonus(s.max_combo) };
                let note = if repeat {
                    "Practice XP for repeating a finished lesson.".to_string()
                } else if bonus > 0 {
                    format!("Includes +{bonus} for {} correct in a row.", s.max_combo)
                } else {
                    format!("Longest run: {} in a row.", s.max_combo)
                };
                let kind = EventKind::LessonCompleted {
                    unit_id,
                    lesson_index: index,
                    correct,
                    total,
                    max_combo: s.max_combo,
                    words: s.words,
                };
                (
                    Some(kind),
                    Outcome {
                        xp: lesson_xp(s.max_combo, repeat),
                        correct,
                        total,
                        note,
                    },
                )
            }
            Mode::Practice => {
                let note = "The words you missed will come back sooner.".to_string();
                let kind = EventKind::PracticeCompleted {
                    correct,
                    total,
                    words: s.words,
                };
                (
                    Some(kind),
                    Outcome {
                        xp: XP_PRACTICE,
                        correct,
                        total,
                        note,
                    },
                )
            }
            Mode::SkipTest { units, words } => {
                let passed = skip_test_passed(correct, total);
                let skipped = units.len();
                let note = format!(
                    "{skipped} {} marked as done. Their words will come up in review.",
                    if skipped == 1 { "unit is" } else { "units are" }
                );
                let kind = passed.then_some(EventKind::SkipTestPassed {
                    units,
                    correct,
                    total,
                    words,
                });
                (
                    kind,
                    Outcome {
                        xp: XP_SKIP_TEST,
                        correct,
                        total,
                        note,
                    },
                )
            }
        };
        outcome.set_value(out);
        let Some(kind) = kind else {
            stage.set(Stage::TestFailed);
            return;
        };
        if event.with_value(Option::is_none) {
            event.set_value(Some(util::new_event(kind)));
        }
        submit.run(());
    };

    let on_continue = Callback::new(move |_: ()| {
        let p = pos.get_untracked();
        let (idx, retry) = queue.with_untracked(|q| q[p]);
        if current.get_untracked() == Some(false) && !retry && !is_test {
            queue.update(|q| q.push((idx, true)));
        }
        current.set(None);
        if p + 1 < queue.with_untracked(Vec::len) {
            pos.set(p + 1);
        } else {
            finish();
        }
    });

    // Bumped when listening or speaking is turned off or back on, to show the
    // exercise on screen again in its other form.
    let switched = RwSignal::new(0u32);
    // "Can't listen now" / "Can't speak now": turned off for a while, this
    // exercise and later ones become word banks into English.
    let on_cant = Callback::new(move |sense: Sense| {
        store::set_off(sense, Some(Off::Until(util::now_ms() + store::OFF_FOR_MS)));
        let (idx, _) = queue.with_untracked(|q| q[pos.get_untracked()]);
        if exercises.with_value(|e| e[idx].as_word_bank().is_some()) {
            switched.update(|n| *n += 1);
        } else {
            // No translation to build: skip it instead.
            on_skip.run(());
            on_continue.run(());
        }
    });

    let navigate = use_navigate();
    let quit = move |_| {
        let started = pos.get_untracked() > 0 || current.get_untracked().is_some();
        if !started || util::confirm(&format!("Quit this {noun}? Your answers so far will be lost.")) {
            navigate("/", Default::default());
        }
    };

    let exercise_view = move || {
        switched.track();
        let p = pos.get();
        let (idx, retry) = queue.with_untracked(|q| q[p]);
        let ex = exercises.with_value(|e| e[idx].clone());
        let word_bank = Sense::of(ex.kind)
            .filter(|s| store::off(*s).is_some())
            .and_then(|s| Some((s, ex.as_word_bank()?)));
        let (ex, audio_off) = match word_bank {
            Some((sense, wb)) => {
                let on_turn_on = Callback::new(move |_: ()| {
                    store::set_off(sense, None);
                    switched.update(|n| *n += 1);
                });
                (wb, Some(AudioOff { sense, on_turn_on }))
            }
            None => (ex, None),
        };
        view! { <ExerciseView ex retry on_result on_continue on_cant audio_off/> }
    };

    move || match stage.get() {
        Stage::Playing => {
            let quit = quit.clone();
            view! {
                <div class="player">
                    <div class="player-top">
                        <button class="icon-btn" aria-label=format!("Quit {noun}") on:click=quit>
                            <Close/>
                        </button>
                        <div class="bar player-bar" role="progressbar">
                            <div class="bar-fill" style=move || format!("width:{:.1}%", progress_pct())></div>
                        </div>
                        <Show when=move || { !is_test && combo.get() >= 3 }>
                            <span class="combo" title="Correct answers in a row">
                                <Bolt/>
                                {move || combo.get()}
                            </span>
                        </Show>
                    </div>
                    {exercise_view}
                </div>
            }
            .into_any()
        }
        Stage::Submitting => view! { <Loading label="Saving your progress…"/> }.into_any(),
        Stage::Done(after) => {
            let title = match noun {
                "lesson" => "Lesson complete",
                "test" => "Test passed",
                _ => "Practice complete",
            };
            view! { <EndScreen title outcome=outcome.get_value() before=before.clone() after/> }.into_any()
        }
        Stage::TestFailed => {
            let o = outcome.get_value();
            let need = (o.total * SKIP_PASS_PERCENT).div_ceil(100);
            view! {
                <div class="end-screen">
                    <h1>"Not passed this time"</h1>
                    <div class="end-marks">
                        <Grade correct=o.correct total=o.total/>
                    </div>
                    <p class="end-note">
                        {format!(
                            "You needed {need} of {} right ({SKIP_PASS_PERCENT}%). Nothing is lost: keep going \
                             with the lessons, or try a new test.",
                            o.total
                        )}
                    </p>
                    <button class="btn btn-primary btn-block btn-big" on:click=move |_| restart.run(false)>
                        "Try a new test"
                    </button>
                    <A href="/" attr:class="btn btn-block">"Back to the course"</A>
                </div>
            }
            .into_any()
        }
    }
}

/// The score, circled in red pen.
#[component]
pub fn Grade(correct: u32, total: u32) -> impl IntoView {
    view! {
        <div class="grade" role="img" aria-label=format!("{correct} of {total} right first time")>
            <span class="grade-score">{correct}</span>
            <span class="grade-total">{format!("/{total}")}</span>
        </div>
    }
}

#[component]
fn EndScreen(title: &'static str, outcome: Outcome, before: Progress, after: Option<Progress>) -> impl IntoView {
    let Outcome {
        xp,
        correct,
        total,
        note,
    } = outcome;
    view! {
        <div class="end-screen">
            <h1>{title}</h1>
            <div class="end-marks">
                <Grade correct total/>
                <div class="xp-earned">
                    <span class="xp-number">{format!("+{xp}")}</span>
                    <span class="xp-unit">"XP"</span>
                </div>
            </div>
            <p class="end-note">{format!("{correct} of {total} right first time. {note}")}</p>
            <EndStats before after/>
            <A href="/" attr:class="btn btn-primary btn-block btn-big">"Continue"</A>
        </div>
    }
}

/// Streak and daily goal after finishing something.
#[component]
pub fn EndStats(before: Progress, after: Option<Progress>) -> impl IntoView {
    let stats = after.map(|p| {
        let started_today = !before.streak_today && p.streak_today;
        let goal = p.daily_goal.max(1);
        let pct = (p.today_xp as f64 / goal as f64 * 100.0).min(100.0);
        let met = p.today_xp >= goal;
        view! {
            <div class="end-row" class:highlight=started_today>
                <Flame/>
                <span>
                    <strong>{format!("{} day streak", p.streak)}</strong>
                    {started_today.then(|| view! { <span class="end-sub">"Today counts towards it."</span> })}
                </span>
            </div>
            <div class="end-row end-goal">
                <span class="end-goal-label">
                    <span>"Daily goal"</span>
                    <span class:goal-met=met>{format!("{} of {} XP", p.today_xp, p.daily_goal)}</span>
                </span>
                <span class="bar">
                    <span class="bar-fill" class:done=met style=format!("width:{pct:.1}%")></span>
                </span>
            </div>
        }
    });
    let waiting = (sync::pending() > 0).then(
        || view! { <p class="end-sub sync-note">"Saved on this device. It will sync when you're back online."</p> },
    );
    view! { <div class="end-stats">{stats}{waiting}</div> }
}

// ---------------------------------------------------------------------------
// One exercise

#[derive(Clone, PartialEq)]
enum Feedback {
    Correct {
        note: Option<String>,
    },
    /// `given` is the learner's answer, shown struck through next to the right one.
    Wrong {
        expected: String,
        given: Option<String>,
    },
    Matched {
        clean: bool,
    },
    /// A spoken sentence, with what the speech recogniser heard.
    Spoken {
        passed: bool,
        transcript: String,
    },
}

#[derive(Clone, PartialEq)]
enum Dispute {
    Idle,
    Pending,
    Done { accepted: bool, explanation: String },
    Error(String),
}

fn instruction(kind: Kind, lang: Lang) -> String {
    match kind {
        Kind::TranslateToTarget => format!("Write this in {}", lang.name()),
        Kind::TranslateToEnglish => "Write this in English".into(),
        Kind::WordBankToTarget => format!("Build this in {}", lang.name()),
        Kind::WordBankToEnglish => "Build this in English".into(),
        Kind::MultipleChoice => "Choose the right answer".into(),
        Kind::FillBlank => "Fill in the blank".into(),
        Kind::ListenType => "Type what you hear".into(),
        Kind::ListenRepeat => "Listen and repeat".into(),
        Kind::MatchPairs => "Match the pairs".into(),
    }
}

/// Whether the prompt is written in the target language.
fn prompt_in_target(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::TranslateToEnglish | Kind::WordBankToEnglish | Kind::FillBlank | Kind::ListenRepeat
    )
}

/// Kinds whose audio speaks the expected answer: it's offered only after checking.
fn audio_reveals_answer(kind: Kind) -> bool {
    matches!(kind, Kind::TranslateToTarget | Kind::WordBankToTarget | Kind::FillBlank)
}

/// Lowercase letters and digits only, for loose text comparison.
fn loose(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn word_bank_tiles(ex: &Exercise) -> Vec<String> {
    let mut tiles = if ex.options.is_empty() {
        ex.canonical_answer().map(tiles_of).unwrap_or_default()
    } else {
        ex.options.clone()
    };
    let original = tiles.clone();
    for _ in 0..4 {
        util::shuffle(&mut tiles);
        if tiles.len() < 2 || tiles != original {
            break;
        }
    }
    tiles
}

/// A listening or speaking exercise shown as a word bank (see `ExerciseView`).
#[derive(Clone, Copy)]
pub struct AudioOff {
    sense: Sense,
    /// Turn the sense back on and show the exercise as it was.
    on_turn_on: Callback<()>,
}

#[component]
pub fn ExerciseView(
    ex: Exercise,
    retry: bool,
    on_result: Callback<bool>,
    on_continue: Callback<()>,
    /// Multiple-choice options are English (story questions).
    #[prop(optional)]
    english_options: bool,
    /// "Can't listen now" or "Can't speak now" was pressed. Without it the
    /// exercise counts as done.
    #[prop(optional)]
    on_cant: Option<Callback<Sense>>,
    /// Set when this is a listening or speaking exercise shown as a word bank.
    #[prop(default = None)]
    audio_off: Option<AudioOff>,
) -> impl IntoView {
    let kind = ex.kind;
    let lang = ex.lang;
    let feedback = RwSignal::new(None::<Feedback>);
    let dispute = RwSignal::new(Dispute::Idle);
    let report_open = RwSignal::new(false);
    let locked = Signal::derive(move || feedback.with(Option::is_some));

    // Answer state for the different kinds.
    let text = RwSignal::new(String::new());
    let tiles = StoredValue::new(if kind.is_word_bank() {
        word_bank_tiles(&ex)
    } else {
        Vec::new()
    });
    let picked = RwSignal::new(Vec::<usize>::new());
    let choice = RwSignal::new(None::<usize>);
    // Which words of a spoken sentence were heard.
    let spoken = RwSignal::new(None::<SpeechScore>);
    // Audio of the answer itself, played with the feedback.
    let answer_audio = StoredValue::new(
        ex.audio
            .as_deref()
            .filter(|_| audio_reveals_answer(kind))
            .map(util::audio_url),
    );
    let ex = StoredValue::new(ex);

    let without_audio = audio_off.is_some();
    // Don't play sounds at someone who said they can't listen.
    let can_listen = store::off(Sense::Listening).is_none();
    if let Some(audio) = ex.with_value(|e| e.audio.clone())
        && matches!(kind, Kind::ListenType | Kind::ListenRepeat | Kind::TranslateToEnglish)
        && can_listen
    {
        util::play_audio(&util::audio_url(&audio));
    }

    let picked_words = move || -> Vec<String> {
        let idx = picked.get_untracked();
        tiles.with_value(|t| idx.iter().filter_map(|i| t.get(*i).cloned()).collect())
    };
    let answer_text = move || -> String {
        if kind.is_word_bank() {
            picked_words().join(" ")
        } else {
            text.get_untracked()
        }
    };

    let can_check = move || match kind {
        k if k.is_typed() => text.with(|t| !t.trim().is_empty()),
        k if k.is_word_bank() => picked.with(|p| !p.is_empty()),
        Kind::MultipleChoice => choice.with(Option::is_some),
        _ => false,
    };

    let grade = move || {
        if feedback.get_untracked().is_some() || !can_check() {
            return;
        }
        let verdict = ex.with_value(|e| match kind {
            k if k.is_typed() => check(&text.get_untracked(), &e.answers),
            k if k.is_word_bank() => check_tiles(&picked_words(), &e.answers),
            _ => {
                let chosen = choice.get_untracked().and_then(|i| e.options.get(i));
                let expected = e.canonical_answer().unwrap_or_default().to_string();
                if chosen.is_some_and(|c| *c == expected) {
                    Verdict::Correct
                } else {
                    Verdict::Wrong { expected }
                }
            }
        });
        let correct = verdict.is_correct();
        feedback.set(Some(match verdict {
            Verdict::Correct => Feedback::Correct { note: None },
            Verdict::CorrectWithNote { note, expected } => Feedback::Correct {
                note: Some(format!("{}: {}", note.message(), expected)),
            },
            Verdict::Wrong { expected } => Feedback::Wrong {
                expected,
                given: (kind.is_typed() || kind.is_word_bank())
                    .then(answer_text)
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty()),
            },
        }));
        on_result.run(correct);
        if let Some(url) = answer_audio.get_value().filter(|_| can_listen) {
            util::play_audio(&url);
        }
    };

    let advance = move || {
        if feedback.get_untracked().is_some()
            && dispute.get_untracked() != Dispute::Pending
            && !report_open.get_untracked()
        {
            on_continue.run(());
        }
    };

    // Enter checks, then continues. Buttons handle Enter themselves.
    let handle = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "Enter" || report_open.get_untracked() || ev.is_composing() {
            return;
        }
        let on_button = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .is_some_and(|el| matches!(el.tag_name().as_str(), "BUTTON" | "A" | "SELECT"));
        if on_button {
            return;
        }
        ev.prevent_default();
        if feedback.get_untracked().is_some() {
            advance();
        } else {
            grade();
        }
    });
    on_cleanup(move || handle.remove());

    let on_matched = Callback::new(move |clean: bool| {
        if feedback.try_set(Some(Feedback::Matched { clean })).is_none() {
            on_result.run(clean);
        }
    });

    let on_scored = Callback::new(move |resp: SpeakResp| {
        let passed = resp.score.passed();
        spoken.set(Some(resp.score));
        if feedback
            .try_set(Some(Feedback::Spoken {
                passed,
                transcript: resp.transcript,
            }))
            .is_none()
        {
            on_result.run(passed);
        }
    });
    let cant = move |_| match (on_cant, Sense::of(kind)) {
        (Some(cb), Some(sense)) => cb.run(sense),
        _ => {
            on_result.run(true);
            on_continue.run(());
        }
    };

    let start_dispute = move |_| {
        let answer = answer_text();
        let exercise_id = ex.with_value(|e| e.id.clone());
        dispute.set(Dispute::Pending);
        spawn_local(async move {
            let req = DisputeReq {
                exercise_id,
                answer,
                without_audio,
            };
            match api::post::<_, DisputeResp>("/api/dispute", &req).await {
                Ok(resp) => {
                    if resp.accepted && feedback.try_set(Some(Feedback::Correct { note: None })).is_none() {
                        on_result.run(true);
                    }
                    dispute.set(Dispute::Done {
                        accepted: resp.accepted,
                        explanation: resp.explanation,
                    });
                }
                Err(e) => dispute.set(Dispute::Error(e)),
            }
        });
    };

    // --- Prompt area
    let (prompt, audio, audio_text) = ex.with_value(|e| (e.prompt.clone(), e.audio.clone(), e.audio_text.clone()));
    let hide_prompt = match kind {
        // Don't give the answer away when the prompt is the sentence itself.
        Kind::ListenType => ex.with_value(|e| prompt.trim().is_empty() || check(&prompt, &e.answers).is_correct()),
        Kind::ListenRepeat => {
            audio_text.as_deref().is_some_and(|t| t.trim() == prompt.trim()) || prompt.trim().is_empty()
        }
        _ => prompt.trim().is_empty(),
    } || loose(&prompt) == loose(&instruction(kind, lang));
    let target_lang = lang.code();
    let prompt_lang = if prompt_in_target(kind) { target_lang } else { "en" };
    let prompt_view = (!hide_prompt).then(|| {
        if kind == Kind::FillBlank {
            view! { <p class="prompt" lang=prompt_lang>{render_blanks(&prompt)}</p> }.into_any()
        } else {
            let class = if kind == Kind::MatchPairs {
                "prompt prompt-small"
            } else {
                "prompt"
            };
            view! { <p class=class lang=prompt_lang>{prompt.clone()}</p> }.into_any()
        }
    });
    let big_audio = matches!(kind, Kind::ListenType | Kind::ListenRepeat);
    let audio_view = match audio.clone().filter(|_| !audio_reveals_answer(kind)) {
        Some(id) => {
            let url = util::audio_url(&id);
            let class = if big_audio { "speaker speaker-big" } else { "speaker" };
            Some(view! {
                <button class=class type="button" aria-label="Play audio" on:click=move |_| util::play_audio(&url)>
                    <Speaker/>
                </button>
            })
        }
        None => None,
    };
    // The sentence to say; after scoring, words that weren't heard are marked.
    let sentence = move |text: String| {
        view! {
            <p class="prompt" lang=target_lang>
                {move || match spoken.get() {
                    Some(score) => score
                        .words
                        .into_iter()
                        .enumerate()
                        .map(|(i, w)| {
                            let space = if i > 0 { " " } else { "" };
                            view! {
                                {space}
                                <span class:word-missed=!w.heard>{w.text}</span>
                            }
                        })
                        .collect_view()
                        .into_any(),
                    None => text.clone().into_any(),
                }}
            </p>
        }
    };
    let missing_audio = (big_audio && audio.is_none()).then(|| {
        view! {
            <p class="muted">"Audio isn't available for this exercise."</p>
            {sentence(audio_text.clone().unwrap_or_default())}
        }
    });
    let repeat_text = (kind == Kind::ListenRepeat && audio.is_some())
        .then(|| audio_text.clone())
        .flatten()
        .map(sentence);

    // --- Answer area
    let answer_view = match kind {
        k if k.is_typed() => {
            let accents = k.answer_in_target().then_some(lang);
            let on_enter = Callback::new(move |_: ()| {
                if feedback.get_untracked().is_some() {
                    advance()
                } else {
                    grade()
                }
            });
            view! { <TypedAnswer text accents locked on_enter answer_lang=if k.answer_in_target() { target_lang } else { "en" }/> }.into_any()
        }
        k if k.is_word_bank() => {
            let tile_lang = if k.answer_in_target() { target_lang } else { "en" };
            view! { <WordBank tiles=tiles.get_value() picked locked lang=tile_lang/> }.into_any()
        }
        Kind::MultipleChoice => {
            let options = ex.with_value(|e| e.options.clone());
            // "What does «el pan» mean?" has English options; "Which one means …?" has target-language ones.
            let option_lang = if english_options || prompt.trim_start().to_lowercase().starts_with("what does") {
                "en"
            } else {
                target_lang
            };
            view! { <Choices options choice locked lang=option_lang/> }.into_any()
        }
        Kind::MatchPairs => {
            let pairs = ex.with_value(|e| e.pairs.clone());
            view! { <MatchPairs pairs on_done=on_matched lang=target_lang/> }.into_any()
        }
        _ => {
            let exercise_id = ex.with_value(|e| e.id.clone());
            view! { <ListenRepeat exercise_id locked on_scored/> }.into_any()
        }
    };

    // --- Footer: Check button or feedback panel
    let footer = move || {
        match feedback.get() {
        None => match kind {
            Kind::ListenRepeat => view! {
                <div class="footer">
                    <button class="btn btn-block btn-big" on:click=cant>
                        "Can't speak now"
                    </button>
                </div>
            }
            .into_any(),
            Kind::ListenType => view! {
                <div class="footer">
                    <button class="btn btn-ghost btn-block" on:click=cant>
                        "Can't listen now"
                    </button>
                    <button class="btn btn-primary btn-block btn-big" disabled=move || !can_check() on:click=move |_| grade()>
                        "Check"
                    </button>
                </div>
            }
            .into_any(),
            Kind::MatchPairs => view! { <div class="footer"><p class="muted center">"Tap a word on each side."</p></div> }.into_any(),
            _ => view! {
                <div class="footer">
                    <button class="btn btn-primary btn-block btn-big" disabled=move || !can_check() on:click=move |_| grade()>
                        "Check"
                    </button>
                </div>
            }
            .into_any(),
        },
        Some(fb) => {
            let correct = matches!(
                fb,
                Feedback::Correct { .. } | Feedback::Matched { clean: true } | Feedback::Spoken { passed: true, .. }
            );
            let (title, detail) = match &fb {
                Feedback::Correct { note } => ("Correct".to_string(), note.clone()),
                Feedback::Wrong { .. } => ("Not quite".to_string(), None),
                Feedback::Matched { clean: true } => ("Correct".to_string(), None),
                Feedback::Matched { clean: false } => ("All matched".to_string(), Some("Some pairs were mixed up on the way.".to_string())),
                Feedback::Spoken { transcript, .. } if transcript.is_empty() => (
                    "Nothing heard".to_string(),
                    Some("Check that the microphone is on and speak up.".to_string()),
                ),
                Feedback::Spoken { passed, .. } => {
                    let title = if *passed { "Well said" } else { "Not quite" };
                    let detail = spoken.with_untracked(|s| s.as_ref().map(|s| s.total - s.heard)).filter(|n| *n > 0).map(|n| {
                        if n == 1 { "One word wasn't clear: it's marked above.".to_string() } else { format!("{n} words weren't clear: they're marked above.") }
                    });
                    (title.to_string(), detail)
                }
            };
            let heard = match &fb {
                Feedback::Spoken { transcript, .. } if !transcript.is_empty() => Some(view! {
                    <p class="feedback-detail heard">
                        "We heard: "
                        <q lang=target_lang>{transcript.clone()}</q>
                    </p>
                }),
                _ => None,
            };
            let answer_lang = if kind.answer_in_target() { target_lang } else { "en" };
            let correction = match &fb {
                Feedback::Wrong { expected, given } => Some(view! {
                    <p class="correction">
                        {given.clone().map(|g| view! {
                            <del class="correction-given" lang=answer_lang>
                                <span class="visually-hidden">"Your answer: "</span>
                                {g}
                            </del>
                        })}
                        <ins class="correction-answer" lang=answer_lang>
                            <span class="visually-hidden">"Correct answer: "</span>
                            {expected.clone()}
                        </ins>
                    </p>
                }),
                _ => None,
            };
            let can_dispute = matches!(fb, Feedback::Wrong { .. }) && (kind.is_typed() || kind.is_word_bank());
            view! {
                <div class="footer feedback" class:ok=correct class:bad=!correct role="status">
                    <div class="feedback-text">
                        <div class="feedback-head">
                            <strong class="feedback-title">{title}</strong>
                            {answer_audio.get_value().map(|url| view! {
                                <button class="speaker speaker-small" type="button" aria-label="Play the answer" on:click=move |_| util::play_audio(&url)>
                                    <Speaker/>
                                </button>
                            })}
                        </div>
                        {correction}
                        {detail.map(|d| {
                            let lang = if kind == Kind::ListenRepeat { "en" } else { target_lang };
                            view! { <p class="feedback-detail" lang=lang>{d}</p> }
                        })}
                        {heard}
                        {move || match dispute.get() {
                            Dispute::Idle if can_dispute => view! {
                                <button class="link-btn" on:click=start_dispute>"My answer was right"</button>
                            }.into_any(),
                            Dispute::Pending => view! { <p class="feedback-detail muted">"Checking your answer…"</p> }.into_any(),
                            Dispute::Done { accepted, explanation } => view! {
                                <p class="feedback-detail">
                                    <strong>{if accepted { "Accepted. " } else { "Not accepted. " }}</strong>
                                    {explanation}
                                </p>
                            }.into_any(),
                            Dispute::Error(e) => view! { <p class="feedback-detail error-text">{e}</p> }.into_any(),
                            Dispute::Idle => ().into_any(),
                        }}
                    </div>
                    <button
                        class="btn btn-block btn-big"
                        class:btn-ok=correct
                        class:btn-bad=!correct
                        disabled=move || dispute.get() == Dispute::Pending
                        on:click=move |_| advance()
                    >
                        "Continue"
                    </button>
                </div>
            }
            .into_any()
        }
    }
    };

    let exercise_id = ex.with_value(|e| e.id.clone());
    view! {
        <section class="exercise">
            <div class="exercise-body">
                <p class="instruction">
                    {retry.then(|| view! { <span class="retry-tag">"Again"</span> })}
                    {instruction(kind, lang)}
                </p>
                {audio_off.map(|a| {
                    let what = match a.sense {
                        Sense::Listening => "Listening",
                        Sense::Speaking => "Speaking",
                    };
                    let when = match store::off(a.sense) {
                        Some(Off::Always) => " in your profile",
                        _ => " for now",
                    };
                    view! {
                        <Show when=move || feedback.with(Option::is_none)>
                            <p class="audio-off">
                                {format!("{what} exercises are off{when}, so you're building the English instead. ")}
                                <button class="link-btn" on:click=move |_| a.on_turn_on.run(())>"Turn back on"</button>
                            </p>
                        </Show>
                    }
                })}
                <div class="prompt-row">
                    {audio_view}
                    {prompt_view}
                </div>
                {missing_audio}
                {repeat_text}
                {answer_view}
                <button class="link-btn report-link" on:click=move |_| report_open.set(true)>
                    <Flag/>
                    "Report a problem"
                </button>
            </div>
            {footer}
            <ReportDialog exercise_id open=report_open/>
        </section>
    }
}

fn render_blanks(prompt: &str) -> impl IntoView + use<> {
    let mut parts = Vec::new();
    let mut rest = prompt;
    while let Some(i) = rest.find("___") {
        parts.push(view! { <span>{rest[..i].to_string()}</span> }.into_any());
        parts.push(view! { <span class="blank">"\u{2003}\u{2003}\u{2003}"</span> }.into_any());
        rest = rest[i..].trim_start_matches('_');
    }
    parts.push(view! { <span>{rest.to_string()}</span> }.into_any());
    parts
}

#[component]
fn TypedAnswer(
    text: RwSignal<String>,
    accents: Option<Lang>,
    locked: Signal<bool>,
    on_enter: Callback<()>,
    answer_lang: &'static str,
) -> impl IntoView {
    let input = NodeRef::<html::Textarea>::new();
    Effect::new(move |_| {
        if let Some(el) = input.get() {
            let _ = el.set_attribute("autocorrect", "off");
            let _ = el.focus();
        }
    });
    let insert = move |s: &'static str| {
        let Some(el) = input.get_untracked() else {
            return;
        };
        if locked.get_untracked() {
            return;
        }
        let value: Vec<u16> = el.value().encode_utf16().collect();
        let len = value.len() as u32;
        let start = el.selection_start().ok().flatten().unwrap_or(len).min(len) as usize;
        let end = el.selection_end().ok().flatten().unwrap_or(len).min(len) as usize;
        let (start, end) = (start.min(end), start.max(end));
        let ins: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(value.len() + ins.len());
        out.extend_from_slice(&value[..start]);
        out.extend_from_slice(&ins);
        out.extend_from_slice(&value[end..]);
        let new_value = String::from_utf16_lossy(&out);
        el.set_value(&new_value);
        text.set(new_value);
        let caret = (start + ins.len()) as u32;
        let _ = el.focus();
        let _ = el.set_selection_range(caret, caret);
    };
    let accent_buttons = accents.map(|lang| {
        let buttons = lang
            .accent_chars()
            .iter()
            .map(|c| {
                let c: &'static str = c;
                view! {
                    <button
                        type="button"
                        class="accent"
                        tabindex="-1"
                        disabled=locked
                        on:mousedown=|ev| ev.prevent_default()
                        on:click=move |_| insert(c)
                    >
                        {c}
                    </button>
                }
            })
            .collect_view();
        view! { <div class="accents">{buttons}</div> }
    });
    view! {
        <div class="typed">
            <textarea
                node_ref=input
                class="answer-input"
                rows="3"
                lang=answer_lang
                placeholder="Type your answer"
                autocomplete="off"
                autocapitalize="off"
                spellcheck="false"
                readonly=locked
                prop:value=text
                on:input=move |ev| text.set(event_target_value(&ev))
                on:keydown=move |ev| {
                    if ev.key() == "Enter" && !ev.shift_key() && !ev.is_composing() {
                        ev.prevent_default();
                        ev.stop_propagation();
                        on_enter.run(());
                    }
                }
            ></textarea>
            {accent_buttons}
        </div>
    }
}

#[component]
fn WordBank(
    tiles: Vec<String>,
    picked: RwSignal<Vec<usize>>,
    locked: Signal<bool>,
    lang: &'static str,
) -> impl IntoView {
    let tiles = StoredValue::new(tiles);
    let answer_row = move || {
        picked
            .get()
            .into_iter()
            .enumerate()
            .map(|(slot, i)| {
                let word = tiles.with_value(|t| t[i].clone());
                view! {
                    <button
                        class="tile"
                        lang=lang
                        disabled=locked
                        on:click=move |_| picked.update(|p| { if slot < p.len() { p.remove(slot); } })
                    >
                        {word}
                    </button>
                }
            })
            .collect_view()
    };
    let bank = move || {
        let count = tiles.with_value(Vec::len);
        (0..count)
            .map(|i| {
                let word = tiles.with_value(|t| t[i].clone());
                let used = move || picked.with(|p| p.contains(&i));
                view! {
                    <button
                        class="tile"
                        lang=lang
                        class:used=used
                        disabled=move || used() || locked.get()
                        on:click=move |_| picked.update(|p| { if !p.contains(&i) { p.push(i); } })
                    >
                        {word}
                    </button>
                }
            })
            .collect_view()
    };
    view! {
        <div class="word-bank">
            <div class="answer-row" aria-label="Your answer">{answer_row}</div>
            <div class="bank">{bank}</div>
        </div>
    }
}

#[component]
fn Choices(
    options: Vec<String>,
    choice: RwSignal<Option<usize>>,
    locked: Signal<bool>,
    lang: &'static str,
) -> impl IntoView {
    let buttons = options
        .into_iter()
        .enumerate()
        .map(|(i, opt)| {
            view! {
                <button
                    class="choice"
                    lang=lang
                    class:selected=move || choice.get() == Some(i)
                    disabled=locked
                    on:click=move |_| choice.set(Some(i))
                >
                    {opt}
                </button>
            }
        })
        .collect_view();
    view! { <div class="choices">{buttons}</div> }
}

#[component]
fn MatchPairs(pairs: Vec<Pair>, on_done: Callback<bool>, lang: &'static str) -> impl IntoView {
    let n = pairs.len();
    let mut left: Vec<usize> = (0..n).collect();
    let mut right: Vec<usize> = (0..n).collect();
    util::shuffle(&mut left);
    util::shuffle(&mut right);
    let pairs = StoredValue::new(pairs);
    let left = StoredValue::new(left);
    let right = StoredValue::new(right);
    let sel_left = RwSignal::new(None::<usize>);
    let sel_right = RwSignal::new(None::<usize>);
    let done_left = RwSignal::new(vec![false; n]);
    let done_right = RwSignal::new(vec![false; n]);
    let wrong = RwSignal::new(None::<(usize, usize)>);
    let mistakes = RwSignal::new(0u32);

    if n == 0 {
        set_timeout(move || on_done.run(true), std::time::Duration::from_millis(0));
    }

    let try_match = move || {
        let (Some(l), Some(r)) = (sel_left.get_untracked(), sel_right.get_untracked()) else {
            return;
        };
        let ok = pairs.with_value(|p| {
            let a = &p[left.with_value(|v| v[l])];
            let b = &p[right.with_value(|v| v[r])];
            a.en.trim() == b.en.trim() || a.target.trim() == b.target.trim()
        });
        sel_left.set(None);
        sel_right.set(None);
        if ok {
            done_left.update(|d| d[l] = true);
            done_right.update(|d| d[r] = true);
            if done_left.with_untracked(|d| d.iter().all(|x| *x)) {
                on_done.run(mistakes.get_untracked() == 0);
            }
        } else {
            mistakes.update(|m| *m += 1);
            wrong.set(Some((l, r)));
            set_timeout(
                move || {
                    if wrong.try_get_untracked().flatten() == Some((l, r)) {
                        wrong.set(None);
                    }
                },
                std::time::Duration::from_millis(700),
            );
        }
    };

    let column = move |is_left: bool| {
        (0..n)
            .map(|slot| {
                let text = pairs.with_value(|p| {
                    let pair = &p[if is_left {
                        left.with_value(|v| v[slot])
                    } else {
                        right.with_value(|v| v[slot])
                    }];
                    if is_left { pair.target.clone() } else { pair.en.clone() }
                });
                let (sel, done) = if is_left {
                    (sel_left, done_left)
                } else {
                    (sel_right, done_right)
                };
                let is_wrong =
                    move || wrong.with(|w| w.is_some_and(|(l, r)| if is_left { l == slot } else { r == slot }));
                view! {
                    <button
                        class="pair"
                        class:selected=move || sel.get() == Some(slot)
                        class:matched=move || done.with(|d| d[slot])
                        class:wrong=is_wrong
                        disabled=move || done.with(|d| d[slot])
                        lang=if is_left { lang } else { "en" }
                        on:click=move |_| {
                            sel.set(if sel.get_untracked() == Some(slot) { None } else { Some(slot) });
                            try_match();
                        }
                    >
                        {text}
                    </button>
                }
            })
            .collect_view()
    };
    view! {
        <div class="match">
            <div class="match-col">{column(true)}</div>
            <div class="match-col">{column(false)}</div>
        </div>
    }
}

// ---------------------------------------------------------------------------
// Listen & repeat: record yourself saying the sentence; the server checks it.

/// Recordings stop by themselves after this long.
const MAX_RECORDING_MS: u64 = 15_000;

#[component]
fn ListenRepeat(exercise_id: String, locked: Signal<bool>, on_scored: Callback<SpeakResp>) -> impl IntoView {
    let recording = RwSignal::new(false);
    let checking = RwSignal::new(false);
    let rec_url = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let recorder = StoredValue::new_local(None::<web_sys::MediaRecorder>);
    let exercise_id = StoredValue::new(exercise_id);

    on_cleanup(move || {
        let _ = recorder.try_with_value(|r| {
            if let Some(r) = r
                && r.state() == web_sys::RecordingState::Recording
            {
                let _ = r.stop();
            }
        });
        if let Some(Some(url)) = rec_url.try_get_untracked() {
            let _ = web_sys::Url::revoke_object_url(&url);
        }
    });

    let stop = move || {
        let _ = recorder.try_with_value(|r| {
            if let Some(r) = r
                && r.state() == web_sys::RecordingState::Recording
            {
                let _ = r.stop();
            }
        });
        let _ = recorder.try_set_value(None);
        let _ = recording.try_set(false);
    };

    let check_recording = move |blob: web_sys::Blob| {
        let Some(id) = exercise_id.try_get_value() else { return };
        let _ = checking.try_set(true);
        spawn_local(async move {
            let result = api::post_blob::<SpeakResp>(&format!("/api/speak/{}", api::seg(&id)), blob).await;
            if checking.try_set(false).is_some() {
                return; // moved on to another exercise
            }
            match result {
                Ok(resp) => on_scored.run(resp),
                Err(e) => error.set(Some(e)),
            }
        });
    };

    let start = move |_| {
        error.set(None);
        spawn_local(async move {
            let on_done = move |url: String, blob: web_sys::Blob| {
                if let Some(Some(old)) = rec_url.try_get_untracked() {
                    let _ = web_sys::Url::revoke_object_url(&old);
                }
                if rec_url.try_set(Some(url.clone())).is_some() {
                    let _ = web_sys::Url::revoke_object_url(&url);
                    return;
                }
                check_recording(blob);
            };
            match start_recording(on_done).await {
                Ok(rec) => {
                    if recording.try_set(true).is_some() {
                        let _ = rec.stop();
                        return;
                    }
                    recorder.set_value(Some(rec.clone()));
                    // Stop a recording that was left running.
                    set_timeout(
                        move || {
                            if rec.state() == web_sys::RecordingState::Recording {
                                stop();
                            }
                        },
                        std::time::Duration::from_millis(MAX_RECORDING_MS),
                    );
                }
                Err(e) => {
                    error.try_set(Some(e));
                }
            }
        });
    };

    view! {
        <div class="repeat">
            {move || if locked.get() {
                ().into_any()
            } else if recording.get() {
                view! {
                    <button class="btn btn-record recording" on:click=move |_| stop()>
                        <Stop/>
                        "Stop"
                    </button>
                }.into_any()
            } else if checking.get() {
                view! {
                    <button class="btn btn-record" disabled=true>
                        <Mic/>
                        "Checking…"
                    </button>
                }.into_any()
            } else {
                view! {
                    <button class="btn btn-record" on:click=start>
                        <Mic/>
                        {move || if rec_url.with(Option::is_some) { "Record again" } else { "Record" }}
                    </button>
                }.into_any()
            }}
            {move || rec_url.get().map(|url| view! {
                <div class="recording-playback">
                    <span class="muted">"Your recording"</span>
                    <audio controls src=url></audio>
                </div>
            })}
            {move || error.get().map(|e| view! { <p class="error-text">{e}</p> })}
            {move || (!locked.get()).then(|| view! {
                <p class="muted small">"Listen, then record yourself saying the sentence."</p>
            })}
        </div>
    }
}

/// Start recording from the microphone. When it stops, `on_done` gets an
/// object URL for playback and the recording itself.
async fn start_recording(on_done: impl Fn(String, web_sys::Blob) + 'static) -> Result<web_sys::MediaRecorder, String> {
    use std::cell::RefCell;
    use std::rc::Rc;
    use wasm_bindgen::prelude::*;

    let no_mic = |_| "Couldn't access a microphone. Check the browser's permission.".to_string();
    let devices = web_sys::window()
        .ok_or("No window")?
        .navigator()
        .media_devices()
        .map_err(|_| "Recording isn't supported in this browser.".to_string())?;
    let constraints = web_sys::MediaStreamConstraints::new();
    constraints.set_audio(&JsValue::TRUE);
    let promise = devices.get_user_media_with_constraints(&constraints).map_err(no_mic)?;
    let stream: web_sys::MediaStream = wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(no_mic)?
        .unchecked_into();
    let recorder = web_sys::MediaRecorder::new_with_media_stream(&stream)
        .map_err(|_| "Recording isn't supported in this browser.".to_string())?;

    let chunks: Rc<RefCell<Vec<web_sys::Blob>>> = Rc::default();
    let on_data = {
        let chunks = chunks.clone();
        Closure::<dyn FnMut(web_sys::BlobEvent)>::new(move |ev: web_sys::BlobEvent| {
            if let Some(blob) = ev.data()
                && blob.size() > 0.0
            {
                chunks.borrow_mut().push(blob);
            }
        })
    };
    let mime = recorder.mime_type();
    let on_stop = {
        let stream = stream.clone();
        Closure::<dyn FnMut()>::new(move || {
            for track in stream.get_tracks().iter() {
                if let Ok(track) = track.dyn_into::<web_sys::MediaStreamTrack>() {
                    track.stop();
                }
            }
            let parts = js_sys::Array::new();
            for blob in chunks.borrow_mut().drain(..) {
                parts.push(&blob);
            }
            let options = web_sys::BlobPropertyBag::new();
            options.set_type(&mime);
            if let Ok(blob) = web_sys::Blob::new_with_blob_sequence_and_options(&parts, &options)
                && let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob)
            {
                on_done(url, blob);
            }
        })
    };
    recorder.set_ondataavailable(Some(on_data.as_ref().unchecked_ref()));
    recorder.set_onstop(Some(on_stop.as_ref().unchecked_ref()));
    // The recorder owns these callbacks for the rest of the page's life.
    on_data.forget();
    on_stop.forget();
    recorder.start().map_err(|_| "Couldn't start recording.".to_string())?;
    Ok(recorder)
}

// ---------------------------------------------------------------------------
// Report a problem

#[derive(Clone, PartialEq)]
enum SendState {
    Idle,
    Sending,
    Sent,
    Error(String),
}

#[component]
fn ReportDialog(exercise_id: String, open: RwSignal<bool>) -> impl IntoView {
    let reason = RwSignal::new(None::<ReportReason>);
    let note = RwSignal::new(String::new());
    let status = RwSignal::new(SendState::Idle);
    let exercise_id = StoredValue::new(exercise_id);
    let close = move || {
        open.set(false);
        if status.get_untracked() == SendState::Sent {
            status.set(SendState::Idle);
            reason.set(None);
            note.set(String::new());
        }
    };
    let send = move |_| {
        let Some(r) = reason.get_untracked() else {
            return;
        };
        let req = ReportReq {
            exercise_id: exercise_id.get_value(),
            reason: r,
            note: note.get_untracked().trim().to_string(),
        };
        status.set(SendState::Sending);
        spawn_local(async move {
            match api::post_ok("/api/report", &req).await {
                Ok(()) => status.set(SendState::Sent),
                Err(e) => status.set(SendState::Error(e)),
            }
        });
    };
    let reasons = move || {
        ReportReason::ALL
            .into_iter()
            .map(|r| {
                view! {
                    <label class="radio">
                        <input
                            type="radio"
                            name="report-reason"
                            prop:checked=move || reason.get() == Some(r)
                            on:change=move |_| reason.set(Some(r))
                        />
                        <span>{r.label()}</span>
                    </label>
                }
            })
            .collect_view()
    };
    view! {
        <Show when=move || open.get()>
            <div class="modal-backdrop" on:click=move |_| close()>
                <div
                    class="modal card"
                    role="dialog"
                    aria-modal="true"
                    aria-label="Report a problem"
                    on:click=|ev| ev.stop_propagation()
                >
                    <h2>"Report a problem"</h2>
                    {move || if status.get() == SendState::Sent {
                        view! {
                            <p>"Thanks — we'll take a look. You won't see this exercise again."</p>
                            <div class="modal-actions">
                                <button class="btn btn-primary" on:click=move |_| close()>"Close"</button>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="radios">{reasons()}</div>
                            <label class="field">
                                <span>"Note (optional)"</span>
                                <textarea
                                    rows="3"
                                    prop:value=note
                                    on:input=move |ev| note.set(event_target_value(&ev))
                                ></textarea>
                            </label>
                            {move || match status.get() {
                                SendState::Error(e) => Some(view! { <p class="error-text">{e}</p> }),
                                _ => None,
                            }}
                            <div class="modal-actions">
                                <button class="btn btn-ghost" on:click=move |_| close()>"Cancel"</button>
                                <button
                                    class="btn btn-primary"
                                    disabled=move || reason.with(Option::is_none) || status.get() == SendState::Sending
                                    on:click=send
                                >
                                    {move || if status.get() == SendState::Sending { "Sending…" } else { "Send report" }}
                                </button>
                            </div>
                        }.into_any()
                    }}
                </div>
            </div>
        </Show>
    }
}
