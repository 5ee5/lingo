//! Home: today's status, the next lesson's words, and the course path.

use leptos::prelude::*;
use leptos_router::components::A;
use lingo_core::outline::{Course, Unit};
use lingo_core::progress::Progress;
use wasm_bindgen::JsCast;

use crate::icons::{Check, Flame, Snowflake};
use crate::{COURSE_LANG, api};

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
pub fn lesson_state(
    course: &Course,
    progress: &Progress,
    unit_id: &str,
    index: u32,
) -> Option<LessonState> {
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
    format!("/api/course/{}", COURSE_LANG.code())
}

#[component]
pub fn HomePage() -> impl IntoView {
    let course = LocalResource::new(|| async { api::get::<Course>(&course_path()).await });
    let progress =
        LocalResource::new(|| async { api::get::<Progress>(&api::progress_path()).await });

    let retry = move |_| {
        course.refetch();
        progress.refetch();
    };

    move || match (course.get(), progress.get()) {
        (Some(Ok(c)), Some(Ok(p))) => {
            let current = current_lesson(&c, &p);
            view! {
                <StatusLine progress=p.clone()/>
                <NextUp course=c.clone() current=current.clone()/>
                <CoursePath course=c progress=p current/>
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
    }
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
        </section>
    }
}

/// The next lesson's new words, set like a dictionary page.
#[component]
fn NextUp(course: Course, current: Option<(String, u32)>) -> impl IntoView {
    let Some((unit_id, index)) = current else {
        return view! {
            <section class="next-up">
                <h1 class="next-title">"You've finished every lesson so far"</h1>
                <p class="muted">"New units will appear here as they're added. Until then, repeat any lesson below to practise."</p>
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
    let first = unit.index == 1 && index == 0;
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
            <A href=href attr:class="btn btn-primary btn-big next-start">{format!("Start lesson {}", index + 1)}</A>
        </section>
    }
    .into_any()
}

#[component]
fn CoursePath(course: Course, progress: Progress, current: Option<(String, u32)>) -> impl IntoView {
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
    if course.units.is_empty() {
        return view! { <p class="muted center-block">"The course has no units yet."</p> }.into_any();
    }
    let units = course
        .units
        .iter()
        .map(|unit| view! { <UnitRow unit=unit.clone() progress=progress.clone() current=current.clone()/> })
        .collect_view();
    view! {
        <section class="path" aria-labelledby="path-title">
            <h2 id="path-title" class="section-title">{format!("{} {}", COURSE_LANG.name(), course.units.first().map(|u| u.level.code()).unwrap_or(""))}</h2>
            <ol class="units">{units}</ol>
        </section>
    }
    .into_any()
}

#[component]
fn UnitRow(unit: Unit, progress: Progress, current: Option<(String, u32)>) -> impl IntoView {
    let total = unit.lesson_count();
    let done = progress.completed_in_unit(&unit.id).min(total);
    let current_pos = current.as_ref().filter(|(u, _)| *u == unit.id).map(|(_, i)| *i);
    // A unit is locked when the current lesson lies in an earlier unit.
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
                <div class="squares" aria-label=format!("{done} of {total} lessons done")>{lessons}</div>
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
