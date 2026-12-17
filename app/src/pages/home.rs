//! Home: today's status, the next lesson's words, and the course path.

use leptos::prelude::*;
use leptos_router::components::A;
use lingo_core::outline::{Course, Unit};
use lingo_core::progress::Progress;
use wasm_bindgen::JsCast;

use leptos::task::spawn_local;
use lingo_core::Lang;
use lingo_core::api::{CourseInfo, LessonResp, StoryResp};
use lingo_core::events::EventKind;
use lingo_core::exercise::Lesson;

use crate::icons::{Book, Check, Flame, Snowflake};
use crate::{api, offline, store, sync, util};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LessonState {
    Completed,
    Current,
    Locked,
}

/// The first not-completed lesson in path order (None = course finished).
pub fn current_lesson(course: &Course, progress: &Progress) -> Option<(String, u32)> {
    course
        .lesson_path()
        .into_iter()
        .find(|(u, i)| !progress.is_completed(u, *i))
}

/// Unlocking is strictly linear: everything after the current lesson is locked.
pub fn lesson_state(course: &Course, progress: &Progress, unit_id: &str, index: u32) -> Option<LessonState> {
    let path = course.lesson_path();
    let pos = path.iter().position(|(u, i)| u == unit_id && *i == index)?;
    if progress.is_completed(unit_id, index) {
        return Some(LessonState::Completed);
    }
    let current = path.iter().position(|(u, i)| !progress.is_completed(u, *i));
    Some(match current {
        Some(c) if pos > c => LessonState::Locked,
        _ => LessonState::Current,
    })
}

pub fn course_path() -> String {
    format!("/api/course/{}", store::course_lang().code())
}

#[component]
pub fn HomePage() -> impl IntoView {
    // The course being studied; follows the synced choice from the event log.
    let lang = RwSignal::new(store::course_lang());
    let courses = LocalResource::new(|| async { api::get::<Vec<CourseInfo>>("/api/courses").await });
    let course = LocalResource::new(move || {
        let l = lang.get();
        async move { api::get::<Course>(&format!("/api/course/{}", l.code())).await }
    });
    let progress = LocalResource::new(|| async { sync::progress().await });

    Effect::new(move |_| {
        if let Some(Ok(p)) = progress.get()
            && let Some(chosen) = p.course
            && chosen != lang.get_untracked()
        {
            store::set_course_lang(chosen);
            lang.set(chosen);
        }
    });

    let switch_to = Callback::new(move |to: Lang| {
        store::set_course_lang(to);
        lang.set(to);
        spawn_local(async move {
            let ev = util::new_event(EventKind::CourseChanged { lang: to });
            sync::record(ev).await;
            progress.refetch();
        });
    });

    let retry = move |_| {
        course.refetch();
        progress.refetch();
        courses.refetch();
    };

    let content = move || match (course.get(), progress.get()) {
        (Some(Ok(c)), Some(Ok(p))) if c.lang == lang.get() => {
            download_ahead(&c, &p);
            crate::native::refresh_reminders(&p);
            let current = current_lesson(&c, &p);
            let others: Vec<Lang> = courses
                .get()
                .and_then(Result::ok)
                .unwrap_or_default()
                .into_iter()
                .map(|ci| ci.lang)
                .filter(|l| *l != c.lang)
                .collect();
            view! {
                <StatusLine progress=p.clone()/>
                <NextUp course=c.clone() progress=p.clone() current=current.clone()/>
                <CoursePath course=c progress=p current others switch_to/>
            }
            .into_any()
        }
        (Some(Err(e)), _) | (_, Some(Err(e))) => view! {
            <div class="center-block">
                <p class="error-text">{e}</p>
                <button class="btn" on:click=retry>"Try again"</button>
            </div>
        }
        .into_any(),
        _ => view! { <Loading/> }.into_any(),
    };

    view! {
        <crate::update::UpdateBanner/>
        {content}
    }
}

/// How many upcoming lessons to keep on the device.
const AHEAD: usize = 3;

thread_local! {
    /// When the last download-ahead started (ms), to run it at most every few minutes.
    static LAST_AHEAD: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// Fetch the next lessons, unread stories and a practice set with their
/// audio, so they're kept for offline use (see `offline`).
fn download_ahead(course: &Course, progress: &Progress) {
    let now = util::now_ms();
    if !offline::available() || now - LAST_AHEAD.get() < 5 * 60_000 {
        return;
    }
    LAST_AHEAD.set(now);
    let lessons: Vec<String> = course
        .lesson_path()
        .into_iter()
        .filter(|(u, i)| !progress.is_completed(u, *i))
        .take(AHEAD)
        .map(|(u, i)| format!("/api/lesson/{}/{i}", api::seg(&u)))
        .collect();
    let stories: Vec<String> = course
        .units
        .iter()
        .filter(|u| progress.completed_in_unit(&u.id) >= u.lesson_count() && !progress.stories.contains(&u.id))
        .map(|u| format!("/api/story/{}", api::seg(&u.id)))
        .collect();
    let practice = has_learnt(course, progress).then(|| format!("/api/practice/{}", course.lang.code()));
    spawn_local(async move {
        let mut audio: Vec<String> = Vec::new();
        for path in lessons {
            if let Ok(LessonResp::Ready { lesson }) = api::get::<LessonResp>(&path).await {
                audio.extend(lesson.exercises.into_iter().filter_map(|e| e.audio));
            }
        }
        for path in stories {
            if let Ok(StoryResp::Ready { story }) = api::get::<StoryResp>(&path).await {
                audio.extend(story.lines.into_iter().filter_map(|l| l.audio));
                audio.extend(story.questions.into_iter().filter_map(|e| e.audio));
            }
        }
        if let Some(path) = practice
            && let Ok(lesson) = api::get::<Lesson>(&path).await
        {
            audio.extend(lesson.exercises.into_iter().filter_map(|e| e.audio));
        }
        audio.sort();
        audio.dedup();
        for id in audio {
            let _ = offline::keep_audio(&util::audio_url(&id)).await;
        }
    });
}

#[component]
pub fn Loading(#[prop(optional)] label: Option<&'static str>) -> impl IntoView {
    view! {
        <div class="center-block loading">
            <div class="spinner" aria-hidden="true"></div>
            <p class="muted">{label.unwrap_or("Loading…")}</p>
        </div>
    }
}

/// Streak, freezes and today's XP on one line.
#[component]
fn StatusLine(progress: Progress) -> impl IntoView {
    let goal = progress.daily_goal.max(1);
    let pct = (progress.today_xp as f64 / goal as f64 * 100.0).min(100.0);
    let goal_met = progress.today_xp >= goal;
    let freeze_note = freeze_note(&progress.freezes_used).map(|text| {
        view! {
            <p class="freeze-note" role="status">
                <Snowflake/>
                {text}
            </p>
        }
    });
    view! {
        <section class="status" aria-label="Today">
            <span
                class="status-item streak"
                class:inactive=!progress.streak_today
                title=if progress.streak_today { "Today already counts towards your streak" } else { "Finish a lesson today to keep your streak" }
            >
                <Flame/>
                <strong>{progress.streak}</strong>
                <span class="status-label">{if progress.streak == 1 { "day" } else { "days" }}</span>
            </span>
            <span class="status-item freezes" title="Streak freezes are used automatically on a missed day">
                <Snowflake/>
                <strong>{progress.freezes}</strong>
                <span class="status-label">{if progress.freezes == 1 { "freeze" } else { "freezes" }}</span>
            </span>
            <span class="status-goal" class:goal-met=goal_met>
                <span class="status-label">
                    {format!("{} of {} XP today", progress.today_xp, progress.daily_goal)}
                </span>
                <span class="bar" role="progressbar" aria-valuemin="0" aria-valuemax=goal aria-valuenow=progress.today_xp>
                    <span class="bar-fill" class:done=goal_met style=format!("width:{pct:.1}%")></span>
                </span>
            </span>
            {freeze_note}
        </section>
    }
}

/// Tells the learner a freeze covered a recent missed day, so a dropped
/// freeze count doesn't go unexplained.
fn freeze_note(days_ago: &[u32]) -> Option<&'static str> {
    match days_ago {
        [] => None,
        [1] => Some("You missed yesterday, so a streak freeze kept your streak going."),
        [2] => Some("You missed the day before yesterday, so a streak freeze kept your streak going."),
        _ => Some("You missed the last two days, so two streak freezes kept your streak going."),
    }
}

/// Whether the learner has finished any lesson in this course (so practice has words).
fn has_learnt(course: &Course, progress: &Progress) -> bool {
    course.units.iter().any(|u| progress.completed_in_unit(&u.id) > 0)
}

/// The next lesson's new words, set like a dictionary page.
#[component]
fn NextUp(course: Course, progress: Progress, current: Option<(String, u32)>) -> impl IntoView {
    let practice = has_learnt(&course, &progress).then(|| {
        view! { <A href="/practice" attr:class="btn next-practice">"Practise your words"</A> }
    });
    let Some((unit_id, index)) = current else {
        return view! {
            <section class="next-up">
                <h1 class="next-title">"You've finished every lesson so far"</h1>
                <p class="muted">"New units will appear here as they're added. Until then, practise your words or repeat any lesson below."</p>
                <div class="next-actions">{practice}</div>
            </section>
        }
        .into_any();
    };
    let Some(unit) = course.unit(&unit_id).cloned() else {
        return ().into_any();
    };
    let lang = course.lang.code();
    let href = format!("/lesson/{}/{}", api::seg(&unit_id), index);
    let words = unit
        .lesson_words(index)
        .iter()
        .map(|w| {
            view! {
                <div class="entry">
                    <dt lang=lang>{w.text.clone()}</dt>
                    <dd>{w.en.clone()}</dd>
                </div>
            }
        })
        .collect_view();
    let first = course.units.first().is_some_and(|u| u.id == unit.id) && index == 0;
    view! {
        <section class="next-up">
            <h1 class="next-title">
                {if first {
                    format!("Your first lesson: {}", unit.title)
                } else {
                    format!("Next up: lesson {} of {}", index + 1, unit.title)
                }}
            </h1>
            <dl class="dictionary">{words}</dl>
            <div class="next-actions">
                <A href=href attr:class="btn btn-primary btn-big next-start">{format!("Start lesson {}", index + 1)}</A>
                {practice}
            </div>
        </section>
    }
    .into_any()
}

#[component]
fn CoursePath(
    course: Course,
    progress: Progress,
    current: Option<(String, u32)>,
    others: Vec<Lang>,
    switch_to: Callback<Lang>,
) -> impl IntoView {
    // Bring the current unit into view once rendered, when it's far down the page.
    request_animation_frame(|| {
        let el = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("current-unit"))
            .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
        if let Some(el) = el.filter(|e| e.offset_top() > 900) {
            let opts = web_sys::ScrollIntoViewOptions::new();
            opts.set_block(web_sys::ScrollLogicalPosition::Center);
            el.scroll_into_view_with_scroll_into_view_options(&opts);
        }
    });
    let switcher = others
        .into_iter()
        .map(|l| {
            view! {
                <button class="link-btn course-switch" on:click=move |_| switch_to.run(l)>
                    {format!("Switch to {}", l.name())}
                </button>
            }
        })
        .collect_view();
    let title = view! {
        <div class="path-head">
            <h2 id="path-title" class="section-title">{format!("{} course", course.lang.name())}</h2>
            {switcher}
        </div>
    };
    if course.units.is_empty() {
        return view! { {title} <p class="muted">"This course has no units yet."</p> }.into_any();
    }
    let current_unit = current.as_ref().map(|(u, _)| u.clone());
    let current_pos = current_unit
        .as_ref()
        .and_then(|cu| course.units.iter().position(|u| &u.id == cu));
    let mut last_level = None;
    let rows = course
        .units
        .iter()
        .enumerate()
        .map(|(i, unit)| {
            let level_head = (last_level != Some(unit.level)).then(|| {
                last_level = Some(unit.level);
                view! { <li class="level-head" aria-hidden="true">{format!("Level {}", unit.level)}</li> }
            });
            let skippable = current_pos.is_some_and(|c| i > c);
            view! {
                {level_head}
                <UnitRow unit=unit.clone() progress=progress.clone() current=current.clone() skippable/>
            }
        })
        .collect_view();
    view! {
        <section class="path" aria-labelledby="path-title">
            {title}
            <ol class="units">{rows}</ol>
        </section>
    }
    .into_any()
}

#[component]
fn UnitRow(unit: Unit, progress: Progress, current: Option<(String, u32)>, skippable: bool) -> impl IntoView {
    let total = unit.lesson_count();
    let done = progress.completed_in_unit(&unit.id).min(total);
    let current_pos = current.as_ref().filter(|(u, _)| *u == unit.id).map(|(_, i)| *i);
    let unit_locked = done == 0 && current_pos.is_none() && current.is_some();
    let lessons = (0..total)
        .map(|i| {
            let state = if progress.is_completed(&unit.id, i) {
                LessonState::Completed
            } else if current_pos == Some(i) {
                LessonState::Current
            } else {
                LessonState::Locked
            };
            view! { <LessonSquare unit_id=unit.id.clone() index=i state=state/> }
        })
        .collect_view();
    let story_href = format!("/story/{}", api::seg(&unit.id));
    let story = if done == total {
        let read = progress.stories.contains(&unit.id);
        view! {
            <A
                href=story_href
                attr:class=if read { "square story read" } else { "square story ready" }
                attr:title=if read { "Story: read. Read it again" } else { "Read this unit's story" }
                attr:aria-label=if read { "Story, read, read again" } else { "Read this unit's story" }
            >
                <Book/>
            </A>
        }
        .into_any()
    } else {
        view! {
            <span class="square story locked" title="The story opens when the unit's lessons are done" aria-label="Story, locked">
                <Book/>
            </span>
        }
        .into_any()
    };
    let skip = skippable.then(|| {
        view! {
            <A href=format!("/skip/{}", api::seg(&unit.id)) attr:class="link-btn skip-link">
                "Skip to here"
            </A>
        }
    });
    view! {
        <li
            class="unit"
            class:locked=unit_locked
            class:complete=done == total
            class:current=current_pos.is_some()
            id=current_pos.map(|_| "current-unit")
        >
            <span class="unit-number" aria-hidden="true">{unit.index}</span>
            <div class="unit-body">
                <h3 class="unit-title">
                    <span class="visually-hidden">{format!("Unit {}: ", unit.index)}</span>
                    {unit.title.clone()}
                </h3>
                <p class="unit-topic">{unit.topic.clone()}</p>
                <div class="squares" aria-label=format!("{done} of {total} lessons done")>{lessons}{story}</div>
                {skip}
            </div>
        </li>
    }
}

#[component]
fn LessonSquare(unit_id: String, index: u32, state: LessonState) -> impl IntoView {
    let href = format!("/lesson/{}/{}", api::seg(&unit_id), index);
    let n = index + 1;
    match state {
        LessonState::Locked => view! {
            <span class="square locked" title=format!("Lesson {n} is locked") aria-label=format!("Lesson {n}, locked")></span>
        }
        .into_any(),
        LessonState::Completed => view! {
            <A href=href attr:class="square completed" attr:title=format!("Lesson {n}: done. Practise it again") attr:aria-label=format!("Lesson {n}, done, practise again")>
                <Check/>
            </A>
        }
        .into_any(),
        LessonState::Current => view! {
            <A href=href attr:class="square current" attr:title=format!("Start lesson {n}") attr:aria-label=format!("Start lesson {n}")>
                <span class="square-n">{n}</span>
            </A>
        }
        .into_any(),
    }
}
