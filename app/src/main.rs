//! Lingo web app (Leptos CSR).

mod api;
mod icons;
mod native;
mod offline;
mod pages;
mod store;
mod sync;
mod update;
mod util;

use icons::Logo;
use leptos::prelude::*;
use leptos_router::components::{A, Redirect, Route, Router, Routes};
use leptos_router::hooks::use_location;
use leptos_router::path;

use pages::{
    admin::AdminPage, auth::AuthPage, home::HomePage, lesson::LessonRoute, lesson::PracticeRoute, lesson::SkipRoute,
    profile::ProfilePage, story::StoryRoute,
};

fn main() {
    console_error_panic_hook::set_once();
    store::apply_theme();
    mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    store::init_auth();
    view! {
        <Router>
            <TopBar/>
            <main class="container">
                <Routes fallback=|| view! { <NotFound/> }>
                    <Route path=path!("/login") view=|| view! { <AuthPage register=false/> }/>
                    <Route path=path!("/register") view=|| view! { <AuthPage register=true/> }/>
                    <Route path=path!("/") view=|| view! { <Protected><HomePage/></Protected> }/>
                    <Route
                        path=path!("/lesson/:unit_id/:index")
                        view=|| view! { <Protected><LessonRoute/></Protected> }
                    />
                    <Route path=path!("/practice") view=|| view! { <Protected><PracticeRoute/></Protected> }/>
                    <Route path=path!("/skip/:unit_id") view=|| view! { <Protected><SkipRoute/></Protected> }/>
                    <Route path=path!("/story/:unit_id") view=|| view! { <Protected><StoryRoute/></Protected> }/>
                    <Route path=path!("/profile") view=|| view! { <Protected><ProfilePage/></Protected> }/>
                    <Route
                        path=path!("/admin")
                        view=|| view! { <Protected admin=true><AdminPage/></Protected> }
                    />
                </Routes>
            </main>
        </Router>
    }
}

/// Renders its children only for a signed-in user (and an admin, if asked).
#[component]
fn Protected(#[prop(optional)] admin: bool, children: ChildrenFn) -> impl IntoView {
    let auth = store::use_auth();
    let access = Memo::new(move |_| match auth.get() {
        None => 0u8,
        Some(u) if admin && !u.is_admin => 1,
        Some(_) => 2,
    });
    move || match access.get() {
        0 => view! { <Redirect path="/login"/> }.into_any(),
        1 => view! { <Redirect path="/"/> }.into_any(),
        _ => children().into_any(),
    }
}

#[component]
fn TopBar() -> impl IntoView {
    let auth = store::use_auth();
    let location = use_location();
    let visible = move || {
        let path = location.pathname.get();
        let playing = ["/lesson/", "/practice", "/skip/", "/story/"]
            .iter()
            .any(|p| path.starts_with(p));
        auth.with(Option::is_some) && !playing
    };
    let is_admin = move || auth.with(|u| u.as_ref().is_some_and(|u| u.is_admin));
    view! {
        <Show when=visible>
            <header class="topbar">
                <nav class="topbar-inner">
                    <A href="/" exact=true attr:class="brand">
                        <Logo/>
                        <span>"lingo"</span>
                    </A>
                    <div class="nav-links">
                        <A href="/" exact=true>"Learn"</A>
                        <A href="/profile">"Profile"</A>
                        <Show when=is_admin>
                            <A href="/admin">"Admin"</A>
                        </Show>
                    </div>
                </nav>
            </header>
        </Show>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    view! {
        <div class="center-block">
            <h1>"Page not found"</h1>
            <A href="/" attr:class="btn">"Go home"</A>
        </div>
    }
}
