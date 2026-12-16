//! /profile: stats, weekly chart, daily goal, reminder (Android app), theme,
//! logout.

use leptos::prelude::*;
use leptos::task::spawn_local;
use lingo_core::events::EventKind;
use lingo_core::progress::{GOAL_CHOICES, Progress};

use super::home::Loading;
use crate::icons::{Flame, Snowflake};
use crate::store::{self, Off, Sense, Theme};
use crate::{api, util};

#[component]
pub fn ProfilePage() -> impl IntoView {
    let auth = store::use_auth();
    let progress = LocalResource::new(|| async { crate::sync::progress().await });
    let email = move || auth.with(|u| u.as_ref().map(|u| u.email.clone()).unwrap_or_default());

    let content = move || match progress.get() {
        None => view! { <Loading/> }.into_any(),
        Some(Err(e)) => view! {
            <div class="center-block">
                <p class="error-text">{e}</p>
                <button class="btn" on:click=move |_| progress.refetch()>"Try again"</button>
            </div>
        }
        .into_any(),
        Some(Ok(p)) => view! {
            <Stats progress=p.clone()/>
            <WeekChart progress=p.clone()/>
            <GoalPicker current=p.daily_goal on_saved=Callback::new(move |_| progress.refetch())/>
            {crate::native::in_app().then(|| view! { <ReminderPicker progress=p.clone()/> })}
        }
        .into_any(),
    };

    view! {
        <div class="profile">
            <header class="profile-head">
                <h1>"Profile"</h1>
                <p class="muted">{email}</p>
            </header>
            {content}
            <ListeningSpeaking/>
            <ThemePicker/>
            <Logout/>
        </div>
    }
}

#[component]
fn Stats(progress: Progress) -> impl IntoView {
    view! {
        <section class="card">
            <h2 class="card-title">"Stats"</h2>
            <div class="stat-grid">
                <div class="stat">
                    <span class="stat-value">{progress.total_xp}</span>
                    <span class="stat-label">"Total XP"</span>
                </div>
                <div class="stat">
                    <span class="stat-value with-icon" class:inactive=!progress.streak_today>
                        <Flame/>
                        {progress.streak}
                    </span>
                    <span class="stat-label">"Current streak"</span>
                </div>
                <div class="stat">
                    <span class="stat-value">{progress.longest_streak}</span>
                    <span class="stat-label">"Longest streak"</span>
                </div>
                <div class="stat">
                    <span class="stat-value with-icon freeze-value">
                        <Snowflake/>
                        {progress.freezes}
                    </span>
                    <span class="stat-label">"Streak freezes"</span>
                </div>
                <div class="stat">
                    <span class="stat-value">{progress.best_day_xp}</span>
                    <span class="stat-label">"Best day (XP)"</span>
                </div>
                <div class="stat">
                    <span class="stat-value">{progress.today_xp}</span>
                    <span class="stat-label">"Today (XP)"</span>
                </div>
            </div>
        </section>
    }
}

#[component]
fn WeekChart(progress: Progress) -> impl IntoView {
    let goal = progress.daily_goal;
    let max = progress.week.iter().map(|d| d.xp).max().unwrap_or(0).max(goal).max(1) as f64;
    let goal_pct = goal as f64 / max * 100.0;
    let last = progress.week.len().saturating_sub(1);
    let bars = progress
        .week
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let pct = d.xp as f64 / max * 100.0;
            let met = d.xp >= goal && d.xp > 0;
            view! {
                <div class="chart-col" title=format!("{}: {} XP", d.date, d.xp)>
                    <div class="chart-bar" class:met=met class:today=i == last style=format!("height:{pct:.1}%")>
                        <span class="chart-value">{d.xp}</span>
                    </div>
                </div>
            }
        })
        .collect_view();
    let labels = progress
        .week
        .iter()
        .enumerate()
        .map(|(i, d)| {
            view! {
                <span class="chart-label" class:today=i == last>
                    {if i == last { "Today" } else { util::weekday(&d.date) }}
                </span>
            }
        })
        .collect_view();
    view! {
        <section class="card">
            <h2 class="card-title">"Last 7 days"</h2>
            <div class="chart" role="img" aria-label="XP earned on each of the last seven days">
                <div class="chart-bars">
                    <div class="chart-goal" style=format!("bottom:{goal_pct:.1}%")>
                        <span>{format!("goal {goal}")}</span>
                    </div>
                    {bars}
                </div>
                <div class="chart-labels">{labels}</div>
            </div>
        </section>
    }
}

#[component]
fn GoalPicker(current: u32, on_saved: Callback<()>) -> impl IntoView {
    let selected = RwSignal::new(current);
    let saving = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let choose = move |xp: u32| {
        if saving.get_untracked() || selected.get_untracked() == xp {
            return;
        }
        selected.set(xp);
        saving.set(true);
        error.set(None);
        spawn_local(async move {
            let ev = util::new_event(EventKind::GoalChanged { xp });
            crate::sync::record(ev).await;
            saving.set(false);
            on_saved.run(());
        });
    };
    let buttons = GOAL_CHOICES
        .into_iter()
        .map(|xp| {
            view! {
                <button
                    class="segment"
                    class:active=move || selected.get() == xp
                    aria-pressed=move || (selected.get() == xp).to_string()
                    disabled=saving
                    on:click=move |_| choose(xp)
                >
                    <strong>{xp}</strong>
                    <span>"XP"</span>
                </button>
            }
        })
        .collect_view();
    view! {
        <section class="card">
            <h2 class="card-title">"Daily goal"</h2>
            <p class="muted small">"How much XP you aim for each day. It doesn't affect your streak."</p>
            <div class="segmented">{buttons}</div>
            {move || error.get().map(|e| view! { <p class="error-text">{e}</p> })}
        </section>
    }
}

/// Daily reminder at a chosen time, only in the Android app. It's skipped on
/// days the goal is already met.
#[component]
fn ReminderPicker(progress: Progress) -> impl IntoView {
    let progress = StoredValue::new(progress);
    let at = RwSignal::new(store::reminder());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<&'static str>);
    let save = move |v: Option<(u32, u32)>| {
        store::set_reminder(v);
        at.set(v);
        progress.with_value(crate::native::refresh_reminders);
    };
    let turn_on = move |_| {
        if busy.get_untracked() || at.get_untracked().is_some() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            if crate::native::allow_notifications().await {
                save(Some((19, 0)));
            } else {
                error.set(Some("Lingo isn't allowed to send notifications. Allow them in Android's settings for Lingo, then try again."));
            }
            busy.set(false);
        });
    };
    let set_time = move |ev: leptos::ev::Event| {
        let v = event_target_value(&ev);
        if let Some((h, m)) = v.split_once(':')
            && let (Ok(h), Ok(m)) = (h.parse::<u32>(), m.parse::<u32>())
            && h < 24
            && m < 60
        {
            save(Some((h, m)));
        }
    };
    let segment = move |on: bool| {
        let active = move || at.get().is_some() == on;
        view! {
            <button
                class="segment"
                class:active=active
                aria-pressed=move || active().to_string()
                disabled=busy
                on:click=move |e| if on { turn_on(e) } else { error.set(None); save(None) }
            >
                {if on { "On" } else { "Off" }}
            </button>
        }
    };
    view! {
        <section class="card">
            <h2 class="card-title">"Daily reminder"</h2>
            <p class="muted small">"A notification on days you haven't reached your goal yet."</p>
            <div class="segmented">{segment(false)}{segment(true)}</div>
            {move || at.get().map(|(h, m)| view! {
                <label class="field reminder-time">
                    <span>"Remind me at"</span>
                    <input type="time" value=format!("{h:02}:{m:02}") on:change=set_time/>
                </label>
            })}
            {move || error.get().map(|e| view! { <p class="error-text">{e}</p> })}
        </section>
    }
}

/// Turn listening or speaking exercises off on this device, for someone who
/// can't hear or speak. They're then done as word banks into English.
#[component]
fn ListeningSpeaking() -> impl IntoView {
    let row = |sense: Sense, label: &'static str| {
        let off = RwSignal::new(store::off(sense));
        let set = move |v: Option<Off>| {
            store::set_off(sense, v);
            off.set(v);
        };
        let segment = move |on: bool| {
            let active = move || off.get().is_none() == on;
            view! {
                <button
                    class="segment"
                    class:active=active
                    aria-pressed=move || active().to_string()
                    on:click=move |_| set(if on { None } else { Some(Off::Always) })
                >
                    {if on { "On" } else { "Off" }}
                </button>
            }
        };
        let until = move || match off.get() {
            Some(Off::Until(t)) => {
                let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(t as f64));
                Some(format!("Off until {:02}:{:02}", d.get_hours(), d.get_minutes()))
            }
            _ => None,
        };
        view! {
            <div class="setting-row">
                <span class="setting-label">
                    {label}
                    {move || until().map(|u| view! { <span class="muted small">{u}</span> })}
                </span>
                <div class="segmented">{segment(true)}{segment(false)}</div>
            </div>
        }
    };
    view! {
        <section class="card">
            <h2 class="card-title">"Listening and speaking"</h2>
            <p class="muted small">
                "Turned off, these exercises ask you to build the English sentence instead. \
                 \"Can't listen now\" and \"Can't speak now\" in a lesson turn them off for an hour."
            </p>
            {row(Sense::Listening, "Listening exercises")}
            {row(Sense::Speaking, "Speaking exercises")}
        </section>
    }
}

#[component]
fn ThemePicker() -> impl IntoView {
    let theme = RwSignal::new(store::theme());
    let buttons = Theme::ALL
        .into_iter()
        .map(|t| {
            view! {
                <button
                    class="segment"
                    class:active=move || theme.get() == t
                    aria-pressed=move || (theme.get() == t).to_string()
                    on:click=move |_| {
                        store::set_theme(t);
                        theme.set(t);
                    }
                >
                    {t.label()}
                </button>
            }
        })
        .collect_view();
    view! {
        <section class="card">
            <h2 class="card-title">"Appearance"</h2>
            <div class="segmented">{buttons}</div>
        </section>
    }
}

#[component]
fn Logout() -> impl IntoView {
    let busy = RwSignal::new(false);
    let logout = move |_| {
        // Results not yet sent would be lost with the local log.
        let waiting = crate::sync::pending();
        if waiting > 0
            && !util::confirm(&format!(
                "{waiting} {} not been sent to the server yet and will be lost. Log out anyway?",
                if waiting == 1 { "result has" } else { "results have" }
            ))
        {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            // Clear local state even if the server can't be reached.
            let _ = api::post_empty("/api/auth/logout").await;
            crate::sync::clear();
            store::clear_session();
        });
    };
    view! {
        <section class="card">
            <button class="btn btn-danger btn-block" disabled=busy on:click=logout>
                {move || if busy.get() { "Logging out…" } else { "Log out" }}
            </button>
        </section>
    }
}
