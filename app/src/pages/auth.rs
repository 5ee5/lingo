//! /login and /register.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::{A, Redirect};
use lingo_core::api::{AuthResp, LoginReq, MIN_PASSWORD_LEN, RegisterReq};

use crate::icons::Logo;
use crate::{api, store};

#[component]
pub fn AuthPage(register: bool) -> impl IntoView {
    let auth = store::use_auth();
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let invite = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let em = email.get_untracked().trim().to_string();
        let pw = password.get_untracked();
        if em.is_empty() || pw.is_empty() {
            error.set(Some("Enter your email and password.".into()));
            return;
        }
        if register && pw.chars().count() < MIN_PASSWORD_LEN {
            error.set(Some(format!(
                "The password needs at least {MIN_PASSWORD_LEN} characters."
            )));
            return;
        }
        let code = invite.get_untracked().trim().to_string();
        error.set(None);
        busy.set(true);
        spawn_local(async move {
            let result: api::ApiResult<AuthResp> = if register {
                let req = RegisterReq {
                    email: em,
                    password: pw,
                    invite: (!code.is_empty()).then_some(code),
                };
                api::post("/api/auth/register", &req).await
            } else {
                api::post(
                    "/api/auth/login",
                    &LoginReq {
                        email: em,
                        password: pw,
                    },
                )
                .await
            };
            busy.set(false);
            match result {
                Ok(resp) => store::save_session(&resp),
                Err(e) => error.set(Some(e)),
            }
        });
    };

    let title = if register {
        "Create your account"
    } else {
        "Welcome back"
    };
    view! {
        <Show when=move || auth.with(Option::is_some)>
            <Redirect path="/"/>
        </Show>
        <div class="auth">
            <div class="auth-brand">
                <Logo/>
                <span>"lingo"</span>
            </div>
            <h1>{title}</h1>
            <form class="card form" on:submit=submit>
                <label class="field">
                    <span>"Email"</span>
                    <input
                        type="email"
                        autocomplete="email"
                        required
                        prop:value=email
                        on:input=move |ev| email.set(event_target_value(&ev))
                    />
                </label>
                <label class="field">
                    <span>"Password"</span>
                    <input
                        type="password"
                        autocomplete=if register { "new-password" } else { "current-password" }
                        required
                        minlength=if register { MIN_PASSWORD_LEN.to_string() } else { String::new() }
                        prop:value=password
                        on:input=move |ev| password.set(event_target_value(&ev))
                    />
                    {register.then(|| view! {
                        <small class="hint">{format!("At least {MIN_PASSWORD_LEN} characters.")}</small>
                    })}
                </label>
                {register.then(|| view! {
                    <label class="field">
                        <span>"Invite code"</span>
                        <input
                            type="text"
                            autocomplete="off"
                            autocapitalize="off"
                            prop:value=invite
                            on:input=move |ev| invite.set(event_target_value(&ev))
                        />
                        <small class="hint">
                            "The very first account doesn't need one and becomes the admin."
                        </small>
                    </label>
                })}
                {move || error.get().map(|e| view! { <p class="error-text" role="alert">{e}</p> })}
                <button class="btn btn-primary btn-block" type="submit" disabled=busy>
                    {move || match (busy.get(), register) {
                        (true, _) => "Please wait…",
                        (false, true) => "Create account",
                        (false, false) => "Log in",
                    }}
                </button>
            </form>
            <p class="auth-switch">
                {if register {
                    view! { "Already have an account? " <A href="/login">"Log in"</A> }.into_any()
                } else {
                    view! { "New here? " <A href="/register">"Create an account"</A> }.into_any()
                }}
            </p>
        </div>
    }
}
