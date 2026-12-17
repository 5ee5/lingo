//! /admin: invites, users, LLM costs, reported exercises and disputed answers.

use leptos::prelude::*;
use leptos::task::spawn_local;
use lingo_core::api::{AdminUser, CostReport, CostRow, DisputeItem, Invite, MIN_PASSWORD_LEN, PasswordReq, ReportItem};
use lingo_core::exercise::{Exercise, Kind};

use super::home::Loading;
use crate::icons::{Copy, Speaker};
use crate::{api, util};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Invites,
    Users,
    Costs,
    Reports,
    Disputes,
}

impl Tab {
    const ALL: [Tab; 5] = [Tab::Invites, Tab::Users, Tab::Costs, Tab::Reports, Tab::Disputes];

    fn label(self) -> &'static str {
        match self {
            Tab::Invites => "Invites",
            Tab::Users => "Users",
            Tab::Costs => "Costs",
            Tab::Reports => "Reports",
            Tab::Disputes => "Disputes",
        }
    }
}

#[component]
pub fn AdminPage() -> impl IntoView {
    let tab = RwSignal::new(Tab::Invites);
    let tabs = Tab::ALL
        .into_iter()
        .map(|t| {
            view! {
                <button
                    class="tab"
                    role="tab"
                    class:active=move || tab.get() == t
                    aria-selected=move || (tab.get() == t).to_string()
                    on:click=move |_| tab.set(t)
                >
                    {t.label()}
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="admin">
            <h1>"Admin"</h1>
            <div class="tabs" role="tablist">{tabs}</div>
            {move || match tab.get() {
                Tab::Invites => view! { <Invites/> }.into_any(),
                Tab::Users => view! { <Users/> }.into_any(),
                Tab::Costs => view! { <Costs/> }.into_any(),
                Tab::Reports => view! { <Reports/> }.into_any(),
                Tab::Disputes => view! { <Disputes/> }.into_any(),
            }}
        </div>
    }
}

fn load_error(e: String, retry: impl Fn() + 'static) -> AnyView {
    view! {
        <div class="center-block">
            <p class="error-text">{e}</p>
            <button class="btn" on:click=move |_| retry()>"Try again"</button>
        </div>
    }
    .into_any()
}

// ---------------------------------------------------------------------------

#[component]
fn Invites() -> impl IntoView {
    let list = LocalResource::new(|| async { api::get::<Vec<Invite>>("/api/admin/invites").await });
    let created = RwSignal::new(None::<String>);
    let copied = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let create = move |_| {
        busy.set(true);
        error.set(None);
        copied.set(false);
        spawn_local(async move {
            match api::post_for::<Invite>("/api/admin/invites").await {
                Ok(inv) => {
                    created.set(Some(inv.code));
                    list.refetch();
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    let revoke = move |code: String| {
        if !util::confirm(&format!("Revoke invite {code}?")) {
            return;
        }
        error.set(None);
        spawn_local(async move {
            match api::delete_ok(&format!("/api/admin/invites/{}", api::seg(&code))).await {
                Ok(()) => list.refetch(),
                Err(e) => error.set(Some(e)),
            }
        });
    };

    let rows = move || match list.get() {
        None => view! { <Loading/> }.into_any(),
        Some(Err(e)) => load_error(e, move || list.refetch()),
        Some(Ok(invites)) if invites.is_empty() => view! { <p class="muted">"No invites yet."</p> }.into_any(),
        Some(Ok(invites)) => {
            let rows = invites
                .into_iter()
                .map(|inv| {
                    let status = if inv.revoked {
                        "Revoked".to_string()
                    } else if let Some(u) = &inv.used_by {
                        format!("Used by {u}")
                    } else {
                        "Unused".to_string()
                    };
                    let can_revoke = !inv.revoked && inv.used_by.is_none();
                    let code = inv.code.clone();
                    view! {
                        <tr class:dim=inv.revoked>
                            <td><code>{inv.code.clone()}</code></td>
                            <td>{util::fmt_date(inv.created_at)}</td>
                            <td>{status}</td>
                            <td class="actions">
                                {can_revoke.then(|| view! {
                                    <button class="btn btn-small btn-ghost" on:click=move |_| revoke(code.clone())>"Revoke"</button>
                                })}
                            </td>
                        </tr>
                    }
                })
                .collect_view();
            view! {
                <div class="table-wrap">
                    <table>
                        <thead><tr><th>"Code"</th><th>"Created"</th><th>"Status"</th><th></th></tr></thead>
                        <tbody>{rows}</tbody>
                    </table>
                </div>
            }
            .into_any()
        }
    };

    view! {
        <section class="card">
            <div class="card-head">
                <h2 class="card-title">"Invite codes"</h2>
                <button class="btn btn-primary" disabled=busy on:click=create>"Create invite"</button>
            </div>
            {move || created.get().map(|code| {
                let c = code.clone();
                view! {
                    <div class="new-invite">
                        <span class="muted">"New invite code"</span>
                        <code class="invite-code">{code}</code>
                        <button
                            class="btn btn-small"
                            on:click=move |_| {
                                util::copy_to_clipboard(&c);
                                copied.set(true);
                            }
                        >
                            <Copy/>
                            {move || if copied.get() { "Copied" } else { "Copy" }}
                        </button>
                    </div>
                }
            })}
            {move || error.get().map(|e| view! { <p class="error-text">{e}</p> })}
            {rows}
        </section>
    }
}

// ---------------------------------------------------------------------------

#[component]
fn Users() -> impl IntoView {
    let list = LocalResource::new(|| async { api::get::<Vec<AdminUser>>("/api/admin/users").await });
    move || match list.get() {
        None => view! { <Loading/> }.into_any(),
        Some(Err(e)) => load_error(e, move || list.refetch()),
        Some(Ok(users)) => {
            let rows = users.into_iter().map(|u| view! { <UserRow user=u/> }).collect_view();
            view! {
                <section class="card">
                    <h2 class="card-title">"Users"</h2>
                    <div class="table-wrap">
                        <table>
                            <thead>
                                <tr><th>"Email"</th><th>"Joined"</th><th class="num">"LLM cost"</th><th></th></tr>
                            </thead>
                            <tbody>{rows}</tbody>
                        </table>
                    </div>
                </section>
            }
            .into_any()
        }
    }
}

#[component]
fn UserRow(user: AdminUser) -> impl IntoView {
    let open = RwSignal::new(false);
    let password = RwSignal::new(String::new());
    let status = RwSignal::new(None::<Result<String, String>>);
    let busy = RwSignal::new(false);
    let id = user.id;
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let pw = password.get_untracked();
        if pw.chars().count() < MIN_PASSWORD_LEN {
            status.set(Some(Err(format!("At least {MIN_PASSWORD_LEN} characters."))));
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let r = api::post_ok(
                &format!("/api/admin/users/{id}/password"),
                &PasswordReq { password: pw },
            )
            .await;
            busy.set(false);
            match r {
                Ok(()) => {
                    password.set(String::new());
                    open.set(false);
                    status.set(Some(Ok("Password reset.".into())));
                }
                Err(e) => status.set(Some(Err(e))),
            }
        });
    };
    view! {
        <tr>
            <td>
                {user.email.clone()}
                {user.is_admin.then(|| view! { <span class="tag">"admin"</span> })}
            </td>
            <td>{util::fmt_date(user.created_at)}</td>
            <td class="num">{util::fmt_usd(user.llm_cost_usd)}</td>
            <td class="actions">
                <button class="btn btn-small btn-ghost" on:click=move |_| open.update(|o| *o = !*o)>
                    "Reset password"
                </button>
            </td>
        </tr>
        <Show when=move || open.get() || status.with(Option::is_some)>
            <tr class="subrow">
                <td colspan="4">
                    <Show when=move || open.get()>
                        <form class="inline-form" on:submit=save>
                            <input
                                type="text"
                                autocomplete="off"
                                placeholder=format!("New password (min {MIN_PASSWORD_LEN})")
                                prop:value=password
                                on:input=move |ev| password.set(event_target_value(&ev))
                            />
                            <button class="btn btn-small btn-primary" type="submit" disabled=busy>"Save"</button>
                        </form>
                    </Show>
                    {move || status.get().map(|s| match s {
                        Ok(m) => view! { <p class="ok-text">{m}</p> }.into_any(),
                        Err(e) => view! { <p class="error-text">{e}</p> }.into_any(),
                    })}
                </td>
            </tr>
        </Show>
    }
}

// ---------------------------------------------------------------------------

#[component]
fn Costs() -> impl IntoView {
    let report = LocalResource::new(|| async { api::get::<CostReport>("/api/admin/costs").await });
    move || match report.get() {
        None => view! { <Loading/> }.into_any(),
        Some(Err(e)) => load_error(e, move || report.refetch()),
        Some(Ok(r)) => view! {
            <section class="card">
                <h2 class="card-title">"LLM cost"</h2>
                <p class="big-number">{util::fmt_usd(r.total_usd)}<span class="muted">" total"</span></p>
            </section>
            <CostTable title="By user" key_label="User" rows=r.by_user/>
            <CostTable title="By day" key_label="Day" rows=r.by_day/>
            <CostTable title="By purpose" key_label="Purpose" rows=r.by_purpose/>
        }
        .into_any(),
    }
}

#[component]
fn CostTable(title: &'static str, key_label: &'static str, rows: Vec<CostRow>) -> impl IntoView {
    let empty = rows.is_empty();
    let body = rows
        .into_iter()
        .map(|r| {
            view! {
                <tr>
                    <td>{r.key}</td>
                    <td class="num">{r.calls}</td>
                    <td class="num">{r.input_tokens}</td>
                    <td class="num">{r.output_tokens}</td>
                    <td class="num">{util::fmt_usd(r.cost_usd)}</td>
                </tr>
            }
        })
        .collect_view();
    view! {
        <section class="card">
            <h2 class="card-title">{title}</h2>
            {if empty {
                view! { <p class="muted">"No calls yet."</p> }.into_any()
            } else {
                view! {
                    <div class="table-wrap">
                        <table>
                            <thead>
                                <tr>
                                    <th>{key_label}</th>
                                    <th class="num">"Calls"</th>
                                    <th class="num">"In tokens"</th>
                                    <th class="num">"Out tokens"</th>
                                    <th class="num">"Cost"</th>
                                </tr>
                            </thead>
                            <tbody>{body}</tbody>
                        </table>
                    </div>
                }
                .into_any()
            }}
        </section>
    }
}

// ---------------------------------------------------------------------------

#[component]
fn Reports() -> impl IntoView {
    let list = LocalResource::new(|| async { api::get::<Vec<ReportItem>>("/api/admin/reports").await });
    let refresh = Callback::new(move |_: ()| list.refetch());
    move || match list.get() {
        None => view! { <Loading/> }.into_any(),
        Some(Err(e)) => load_error(e, move || list.refetch()),
        Some(Ok(items)) if items.is_empty() => view! {
            <section class="card"><p class="muted">"No open reports."</p></section>
        }
        .into_any(),
        Some(Ok(items)) => items
            .into_iter()
            .map(|item| view! { <ReportCard item refresh/> })
            .collect_view()
            .into_any(),
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::TranslateToTarget => "Translate to target",
        Kind::TranslateToEnglish => "Translate to English",
        Kind::WordBankToTarget => "Word bank → target",
        Kind::WordBankToEnglish => "Word bank → English",
        Kind::MultipleChoice => "Multiple choice",
        Kind::FillBlank => "Fill in the blank",
        Kind::ListenType => "Listen & type",
        Kind::ListenRepeat => "Listen & repeat",
        Kind::MatchPairs => "Match pairs",
    }
}

#[component]
fn ExerciseSummary(ex: Exercise) -> impl IntoView {
    let row =
        |label: &'static str, value: String| (!value.is_empty()).then(|| view! { <dt>{label}</dt><dd>{value}</dd> });
    let pairs = ex
        .pairs
        .iter()
        .map(|p| format!("{} = {}", p.target, p.en))
        .collect::<Vec<_>>()
        .join("; ");
    let audio = ex.audio.clone().map(|id| {
        let url = util::audio_url(&id);
        view! {
            <dt>"Audio"</dt>
            <dd>
                <button class="btn btn-small" on:click=move |_| util::play_audio(&url)>
                    <Speaker/>
                    "Play"
                </button>
            </dd>
        }
    });
    view! {
        <dl class="exercise-summary">
            <dt>"Type"</dt>
            <dd>{kind_label(ex.kind)}</dd>
            {row("Prompt", ex.prompt.clone())}
            {row("Audio text", ex.audio_text.clone().unwrap_or_default())}
            {audio}
            {row("Answers", ex.answers.join(" | "))}
            {row("Options", ex.options.join(" | "))}
            {row("Pairs", pairs)}
            {row("Words", ex.word_ids.join(", "))}
        </dl>
    }
}

#[component]
fn ReportCard(item: ReportItem, refresh: Callback<()>) -> impl IntoView {
    let report_id = item.id;
    let exercise_id = item.exercise.id.clone();
    let shown = RwSignal::new(item.exercise.clone());
    let json = RwSignal::new(serde_json::to_string_pretty(&item.exercise).unwrap_or_default());
    let status = RwSignal::new(None::<Result<String, String>>);
    let busy = RwSignal::new(false);
    let ex_path = format!("/api/admin/exercises/{}", api::seg(&exercise_id));

    let run =
        move |done: &'static str, fut: std::pin::Pin<Box<dyn Future<Output = api::ApiResult<()>>>>, reload: bool| {
            busy.set(true);
            status.set(None);
            spawn_local(async move {
                let r = fut.await;
                busy.set(false);
                match r {
                    Ok(()) => {
                        status.set(Some(Ok(done.to_string())));
                        if reload {
                            refresh.run(());
                        }
                    }
                    Err(e) => status.set(Some(Err(e))),
                }
            });
        };

    let save = {
        let ex_path = ex_path.clone();
        move |_| {
            let parsed: Result<Exercise, _> = serde_json::from_str(&json.get_untracked());
            match parsed {
                Ok(ex) => {
                    shown.set(ex.clone());
                    let path = ex_path.clone();
                    run("Saved.", Box::pin(async move { api::put_ok(&path, &ex).await }), false);
                }
                Err(e) => status.set(Some(Err(format!("Invalid exercise JSON: {e}")))),
            }
        }
    };
    let delete = {
        let ex_path = ex_path.clone();
        move |_| {
            if util::confirm("Delete this exercise for everyone?") {
                let path = ex_path.clone();
                run("Deleted.", Box::pin(async move { api::delete_ok(&path).await }), true);
            }
        }
    };
    let regenerate = move |_| {
        if util::confirm("Regenerate the whole lesson this exercise belongs to?") {
            let path = format!("{ex_path}/regenerate");
            run(
                "Regeneration started.",
                Box::pin(async move { api::post_empty(&path).await }),
                true,
            );
        }
    };
    let dismiss = move |_| {
        let path = format!("/api/admin/reports/{report_id}/dismiss");
        run(
            "Dismissed.",
            Box::pin(async move { api::post_empty(&path).await }),
            true,
        );
    };

    let reason = item.reason.label();
    view! {
        <article class="card report">
            <header class="report-head">
                <span class="tag tag-warn">{reason}</span>
                <span class="muted small">{format!("{} · {} · {}", item.reporter, item.lesson_key, util::fmt_datetime(item.created_at))}</span>
            </header>
            {(!item.note.trim().is_empty()).then(|| view! { <blockquote class="report-note">{item.note.clone()}</blockquote> })}
            {move || view! { <ExerciseSummary ex=shown.get()/> }}
            <details class="json-edit" open>
                <summary>"Edit JSON"</summary>
                <textarea
                    class="code"
                    rows="14"
                    spellcheck="false"
                    prop:value=json
                    on:input=move |ev| json.set(event_target_value(&ev))
                ></textarea>
            </details>
            <div class="report-actions">
                <button class="btn btn-small btn-primary" disabled=busy on:click=save>"Save"</button>
                <button class="btn btn-small btn-danger" disabled=busy on:click=delete>"Delete exercise"</button>
                <button class="btn btn-small" disabled=busy on:click=regenerate>"Regenerate lesson"</button>
                <button class="btn btn-small btn-ghost" disabled=busy on:click=dismiss>"Dismiss"</button>
            </div>
            {move || status.get().map(|s| match s {
                Ok(m) => view! { <p class="ok-text">{m}</p> }.into_any(),
                Err(e) => view! { <p class="error-text">{e}</p> }.into_any(),
            })}
        </article>
    }
}

// ---------------------------------------------------------------------------

#[component]
fn Disputes() -> impl IntoView {
    let list = LocalResource::new(|| async { api::get::<Vec<DisputeItem>>("/api/admin/disputes").await });
    let refresh = Callback::new(move |_: ()| list.refetch());
    move || match list.get() {
        None => view! { <Loading/> }.into_any(),
        Some(Err(e)) => load_error(e, move || list.refetch()),
        Some(Ok(items)) if items.is_empty() => view! {
            <section class="card"><p class="muted">"No answers waiting for approval."</p></section>
        }
        .into_any(),
        Some(Ok(items)) => items
            .into_iter()
            .map(|item| view! { <DisputeCard item refresh/> })
            .collect_view()
            .into_any(),
    }
}

/// An answer Claude accepted for one learner. Approving it makes it count for everyone.
#[component]
fn DisputeCard(item: DisputeItem, refresh: Callback<()>) -> impl IntoView {
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let id = item.id;
    let resolve = move |action: &'static str| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post_empty(&format!("/api/admin/disputes/{id}/{action}")).await {
                Ok(()) => refresh.run(()),
                Err(e) => error.set(Some(e)),
            }
            let _ = busy.try_set(false);
        });
    };
    // Show the exercise the way the learner did it.
    let word_bank = item.without_audio.then(|| item.exercise.as_word_bank()).flatten();
    let shown = word_bank.unwrap_or(item.exercise);
    view! {
        <article class="card report">
            <header class="report-head">
                <span class="tag">{if item.without_audio { "Without audio" } else { "Answer" }}</span>
                <span class="muted small">{format!("{} · {} · {}", item.learner, item.lesson_key, util::fmt_datetime(item.created_at))}</span>
            </header>
            <blockquote class="report-note">{item.answer}</blockquote>
            <p class="muted small">{format!("Claude: {}", item.explanation)}</p>
            <ExerciseSummary ex=shown/>
            <div class="report-actions">
                <button class="btn btn-small btn-primary" disabled=busy on:click=move |_| resolve("approve")>"Approve for everyone"</button>
                <button class="btn btn-small btn-danger" disabled=busy on:click=move |_| resolve("reject")>"Reject"</button>
            </div>
            {move || error.get().map(|e| view! { <p class="error-text">{e}</p> })}
        </article>
    }
}
