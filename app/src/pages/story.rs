//! /story/:unit_id — a unit's story: read the dialogue line by line with
//! audio, then answer comprehension questions.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_params_map};
use lingo_core::api::{EventsResp, StoryResp};
use lingo_core::events::EventKind;
use lingo_core::outline::Course;
use lingo_core::progress::{Progress, XP_STORY, XP_STORY_REPEAT};
use lingo_core::story::Story;

use super::home::{Loading, course_path};
use super::lesson::{EndStats, ExerciseView, Grade, Load, LoadState};
use crate::icons::{Close, Speaker};
use crate::{api, util};

const POLL_MS: i32 = 3000;

#[component]
pub fn StoryRoute() -> impl IntoView {
    let params = use_params_map();
    let unit_id = Memo::new(move |_| params.get().get("unit_id").unwrap_or_default());
    move || view! { <StoryPage unit_id=unit_id.get()/> }
}

#[derive(Clone)]
struct ReadyStory {
    story: Story,
    before: Progress,
}

#[component]
fn StoryPage(unit_id: String) -> impl IntoView {
    let load = RwSignal::new(Load::<ReadyStory>::Loading);
    let alive = Arc::new(AtomicBool::new(true));
    {
        let alive = alive.clone();
        on_cleanup(move || alive.store(false, Ordering::Relaxed));
    }
    let start = Callback::new(move |retry: bool| {
        load.set(Load::Loading);
        let alive = alive.clone();
        let unit_id = unit_id.clone();
        spawn_local(async move {
            let result = load_story(&unit_id, retry, &alive, load).await;
            if alive.load(Ordering::Relaxed) {
                load.set(result);
            }
        });
    });
    start.run(false);
    move || match load.get() {
        Load::Ready(r) => view! { <StoryPlayer story=r.story before=r.before/> }.into_any(),
        other => view! { <LoadState load=other noun="story" start/> }.into_any(),
    }
}

async fn load_story(unit_id: &str, retry: bool, alive: &AtomicBool, load: RwSignal<Load<ReadyStory>>) -> Load<ReadyStory> {
    let course = match api::get::<Course>(&course_path()).await {
        Ok(c) => c,
        Err(e) => return Load::Error(e),
    };
    let before = match api::get::<Progress>(&api::progress_path()).await {
        Ok(p) => p,
        Err(e) => return Load::Error(e),
    };
    let Some(unit) = course.unit(unit_id) else {
        return Load::Locked("This story doesn't exist.".into());
    };
    if before.completed_in_unit(unit_id) < unit.lesson_count() {
        return Load::Locked("This story opens when you've finished the unit's lessons.".into());
    }
    let mut path = format!("/api/story/{}", api::seg(unit_id));
    if retry {
        path.push_str("?retry=true");
    }
    let wait = "Stories are written the first time someone opens them. This can take up to a minute.";
    loop {
        match api::get::<StoryResp>(&path).await {
            Ok(StoryResp::Ready { story }) => return Load::Ready(Box::new(ReadyStory { story, before })),
            Ok(StoryResp::Generating) => {
                if !alive.load(Ordering::Relaxed) {
                    return Load::Generating(wait.into());
                }
                load.set(Load::Generating(wait.into()));
                util::sleep_ms(POLL_MS).await;
                if !alive.load(Ordering::Relaxed) {
                    return Load::Generating(wait.into());
                }
                path = path.replace("?retry=true", "");
            }
            Ok(StoryResp::Failed { error }) => return Load::Failed(error),
            Err(e) => return Load::Error(e),
        }
    }
}

#[derive(Clone)]
enum Stage {
    Reading,
    Questions,
    Saving,
    SaveError(String),
    Done(Option<Progress>),
}

#[component]
fn StoryPlayer(story: Story, before: Progress) -> impl IntoView {
    let repeat = before.stories.contains(&story.unit_id);
    let lang = story.lang.code();
    let n_lines = story.lines.len();
    let n_questions = story.questions.len();
    let lines = StoredValue::new(story.lines);
    let questions = StoredValue::new(story.questions);
    let unit_id = story.unit_id;
    // Lines shown so far, and which have their translation open.
    let shown = RwSignal::new(1usize);
    let open = RwSignal::new(vec![false; n_lines]);
    let question = RwSignal::new(0usize);
    let answered = RwSignal::new(false);
    let correct = RwSignal::new(0u32);
    let stage = RwSignal::new(if n_lines == 0 { Stage::Questions } else { Stage::Reading });
    let event = StoredValue::new(None::<lingo_core::events::Event>);

    let play_line = move |i: usize| {
        if let Some(a) = lines.with_value(|l| l.get(i).and_then(|l| l.audio.clone())) {
            util::play_audio(&util::audio_url(&a));
        }
    };
    play_line(0);

    let progress_pct = move || {
        let done = match stage.get() {
            Stage::Reading => shown.get(),
            Stage::Questions => n_lines + question.get() + answered.get() as usize,
            _ => n_lines + n_questions,
        };
        done as f64 / (n_lines + n_questions).max(1) as f64 * 100.0
    };

    let save = Callback::new(move |_: ()| {
        let Some(ev) = event.get_value() else { return };
        stage.set(Stage::Saving);
        spawn_local(async move {
            match api::post::<_, EventsResp>("/api/events", &vec![ev]).await {
                Ok(_) => stage.set(Stage::Done(api::get::<Progress>(&api::progress_path()).await.ok())),
                Err(e) => stage.set(Stage::SaveError(e)),
            }
        });
    });
    let finish = {
        let unit_id = unit_id.clone();
        Callback::new(move |_: ()| {
            if event.with_value(Option::is_none) {
                event.set_value(Some(util::new_event(EventKind::StoryCompleted {
                    unit_id: unit_id.clone(),
                    correct: correct.get_untracked(),
                    total: n_questions as u32,
                })));
            }
            save.run(());
        })
    };

    let next_line = move |_| {
        let s = shown.get_untracked();
        if s < n_lines {
            shown.set(s + 1);
            play_line(s);
            request_animation_frame(|| {
                if let Some(w) = web_sys::window() {
                    w.scroll_to_with_x_and_y(0.0, 1e7);
                }
            });
        } else if n_questions > 0 {
            stage.set(Stage::Questions);
        } else {
            finish.run(());
        }
    };

    let on_result = Callback::new(move |ok: bool| {
        if !answered.get_untracked() {
            answered.set(true);
            correct.update(|c| *c += ok as u32);
        }
    });
    let on_continue = Callback::new(move |_: ()| {
        answered.set(false);
        let q = question.get_untracked();
        if q + 1 < n_questions {
            question.set(q + 1);
        } else {
            finish.run(());
        }
    });

    let navigate = use_navigate();
    let quit = move |_| {
        if util::confirm("Leave this story? You can read it again any time.") {
            navigate("/", Default::default());
        }
    };

    let line_view = move |i: usize| {
        let (speaker, text, en, audio) =
            lines.with_value(|l| (l[i].speaker.clone(), l[i].text.clone(), l[i].en.clone(), l[i].audio.clone()));
        let narration = speaker.is_empty();
        view! {
            <li class="story-line" class:narration=narration>
                {(!narration).then(|| view! { <span class="story-speaker">{speaker}</span> })}
                <div class="story-say">
                    {audio.map(|a| view! {
                        <button class="speaker speaker-small" type="button" aria-label="Play this line" on:click=move |_| util::play_audio(&util::audio_url(&a))>
                            <Speaker/>
                        </button>
                    })}
                    <button
                        class="story-text"
                        type="button"
                        lang=lang
                        aria-expanded=move || open.with(|o| o[i]).to_string()
                        title="Show the English"
                        on:click=move |_| open.update(|o| o[i] = !o[i])
                    >
                        {text}
                    </button>
                </div>
                <Show when=move || open.with(|o| o[i])>
                    <p class="story-en">{en.clone()}</p>
                </Show>
            </li>
        }
    };

    let title = story.title;
    let title_en = story.title_en;
    move || match stage.get() {
        Stage::Reading | Stage::Questions => {
            let quit = quit.clone();
            let reading = matches!(stage.get_untracked(), Stage::Reading);
            let body = if reading {
                view! {
                    <section class="story">
                        <h1 class="story-title" lang=lang>{title.clone()}</h1>
                        <p class="story-title-en">{title_en.clone()}</p>
                        <ol class="story-lines">{move || (0..shown.get()).map(line_view).collect_view()}</ol>
                        <p class="muted small story-hint">"Tap a line to see it in English."</p>
                    </section>
                    <div class="footer">
                        <button class="btn btn-primary btn-block btn-big" on:click=next_line>
                            {move || if shown.get() < n_lines { "Continue" } else { "Answer the questions" }}
                        </button>
                    </div>
                }
                .into_any()
            } else {
                view! {
                    {move || {
                        let q = question.get();
                        let ex = questions.with_value(|qs| qs[q].clone());
                        view! { <ExerciseView ex retry=false on_result on_continue english_options=true/> }
                    }}
                }
                .into_any()
            };
            view! {
                <div class="player">
                    <div class="player-top">
                        <button class="icon-btn" aria-label="Leave story" on:click=quit>
                            <Close/>
                        </button>
                        <div class="bar player-bar" role="progressbar">
                            <div class="bar-fill" style=move || format!("width:{:.1}%", progress_pct())></div>
                        </div>
                    </div>
                    {body}
                </div>
            }
            .into_any()
        }
        Stage::Saving => view! { <Loading label="Saving your progress…"/> }.into_any(),
        Stage::SaveError(e) => view! {
            <div class="center-block">
                <h2>"Couldn't save your progress"</h2>
                <p class="error-text">{e}</p>
                <button class="btn btn-primary" on:click=move |_| save.run(())>"Retry"</button>
            </div>
        }
        .into_any(),
        Stage::Done(after) => {
            let xp = if repeat { XP_STORY_REPEAT } else { XP_STORY };
            let c = correct.get_untracked();
            view! {
                <div class="end-screen">
                    <h1>"Story complete"</h1>
                    <div class="end-marks">
                        <Grade correct=c total=n_questions as u32/>
                        <div class="xp-earned">
                            <span class="xp-number">{format!("+{xp}")}</span>
                            <span class="xp-unit">"XP"</span>
                        </div>
                    </div>
                    <p class="end-note">{format!("{c} of {n_questions} questions right.")}</p>
                    <EndStats before=before.clone() after/>
                    <leptos_router::components::A href="/" attr:class="btn btn-primary btn-block btn-big">"Continue"</leptos_router::components::A>
                </div>
            }
            .into_any()
        }
    }
}
