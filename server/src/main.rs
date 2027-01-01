//! Lingo server: HTTP API, lesson generation, audio, admin and backups.
//!
//! Usage:
//!   lingo-server [serve]                      run the server
//!   lingo-server create-invite                print a new invite code
//!   lingo-server reset-password EMAIL PASS    set a user's password
//!   lingo-server make-admin EMAIL             give a user admin rights
//!   lingo-server backup                       write a backup now
//!   lingo-server check-outline                validate the course outline
//!   lingo-server draft-outline LANG LEVEL UNITS WORDS
//!                                             draft one level of an outline with Claude

mod access_log;
mod admin;
mod auth;
mod auth_limits;
#[cfg(test)]
mod auth_tests;
mod backup;
mod client_ip;
mod config;
mod content;
mod db;
mod disputes;
mod error;
#[cfg(test)]
mod generation_tests;
mod handlers;
mod limits;
mod llm;
mod outline_draft;
mod speech;
mod state;
mod tts;

use anyhow::{Context, bail};
use axum::Router;
use axum::routing::{delete, get, post, put};
use config::Config;
use lingo_core::Lang;
use state::AppState;
use std::sync::{Arc, Mutex};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

fn api_router() -> Router<AppState> {
    Router::new()
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/me", get(auth::me))
        .route("/sync", get(handlers::get_sync))
        .route("/courses", get(handlers::list_courses))
        .route("/course/{lang}", get(handlers::get_course))
        .route("/progress", get(handlers::get_progress))
        .route("/events", get(handlers::get_events).post(handlers::post_events))
        .route("/lesson/{unit_id}/{index}", get(handlers::get_lesson))
        .route("/practice/{lang}", get(handlers::get_practice))
        .route("/skip-test/{unit_id}", get(handlers::get_skip_test))
        .route("/story/{unit_id}", get(handlers::get_story))
        .route("/dispute", post(disputes::dispute))
        .route("/report", post(handlers::report))
        .route("/speak/{exercise_id}", post(handlers::speak))
        .route("/admin/invites", get(admin::list_invites).post(admin::create_invite))
        .route("/admin/invites/{code}", delete(admin::revoke_invite))
        .route("/admin/users", get(admin::list_users))
        .route("/admin/users/{id}/password", post(admin::reset_password))
        .route("/admin/costs", get(admin::costs))
        .route("/admin/reports", get(admin::list_reports))
        .route("/admin/reports/{id}/dismiss", post(admin::dismiss_report))
        .route("/admin/disputes", get(disputes::list))
        .route("/admin/disputes/{id}/approve", post(disputes::approve))
        .route("/admin/disputes/{id}/reject", post(disputes::reject))
        .route(
            "/admin/exercises/{id}",
            put(admin::update_exercise).delete(admin::delete_exercise),
        )
        .route("/admin/exercises/{id}/regenerate", post(admin::regenerate_exercise))
}

async fn build_state(cfg: Config) -> anyhow::Result<AppState> {
    let db = db::connect(&cfg.db_path()).await?;
    let courses = content::load_courses(&cfg.outline_dir)?;
    let llm = match &cfg.anthropic_api_key {
        Some(key) => Some(llm::Llm::new(
            key.clone(),
            cfg.anthropic_base_url.clone(),
            cfg.model.clone(),
            db.clone(),
        )?),
        None => {
            tracing::warn!("ANTHROPIC_API_KEY is not set: lessons can't be generated");
            None
        }
    };
    let voices: Vec<(Lang, std::path::PathBuf)> = [(Lang::Es, &cfg.piper_voice_es), (Lang::Fr, &cfg.piper_voice_fr)]
        .into_iter()
        .filter_map(|(l, p)| p.clone().map(|p| (l, p)))
        .filter(|(l, p)| {
            let ok = p.exists();
            if !ok {
                tracing::warn!("Piper voice for {l} not found at {}", p.display());
            }
            ok
        })
        .collect();
    let tts = if voices.is_empty() {
        tracing::warn!("no Piper voices configured: lessons will have no audio");
        None
    } else {
        Some(tts::Tts {
            piper_bin: cfg.piper_bin.clone(),
            ffmpeg_bin: cfg.ffmpeg_bin.clone(),
            voices,
            audio_dir: cfg.audio_dir(),
        })
    };
    let speech = match &cfg.whisper_url {
        Some(url) => Some(speech::Speech::new(url, &cfg.ffmpeg_bin)),
        None => {
            tracing::warn!("LINGO_WHISPER_URL isn't set: speaking exercises won't be scored");
            None
        }
    };
    let permits = cfg.max_concurrent_generations.max(1);
    Ok(AppState {
        db,
        cfg: Arc::new(cfg),
        courses: Arc::new(courses),
        llm,
        tts,
        speech,
        inflight: Arc::new(Mutex::new(Default::default())),
        gen_permits: Arc::new(tokio::sync::Semaphore::new(permits)),
        auth_limits: Default::default(),
    })
}

/// Caching for the app's own files, so a CDN in front (Cloudflare) never
/// serves a stale page or service worker: HTML and `sw.js` are revalidated
/// every time, and the content-hashed build files are kept for good.
async fn cache_headers(uri: axum::http::Uri, mut resp: axum::response::Response) -> axum::response::Response {
    use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
    let path = uri.path();
    if resp.headers().contains_key(CACHE_CONTROL) || path.starts_with("/api/") {
        return resp;
    }
    let html = resp
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|t| t.as_bytes().starts_with(b"text/html"));
    let hashed = path.starts_with("/snippets/")
        || path
            .rsplit_once('-')
            .is_some_and(|(_, tail)| tail.len() > 16 && tail.as_bytes()[..16].iter().all(u8::is_ascii_hexdigit));
    let value = if html || path == "/sw.js" || path == "/manifest.webmanifest" {
        "no-cache"
    } else if hashed {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(value));
    resp
}

/// The whole HTTP service: the API, audio files and the web app.
fn app(state: AppState) -> Router {
    let cfg = state.cfg.clone();
    let index = cfg.static_dir.join("index.html");
    Router::new()
        .nest("/api", api_router())
        .nest_service("/api/audio", ServeDir::new(cfg.audio_dir()))
        .fallback_service(ServeDir::new(&cfg.static_dir).fallback(ServeFile::new(index)))
        .layer(axum::middleware::map_response(cache_headers))
        .layer(CorsLayer::permissive())
        .layer(axum::middleware::from_fn_with_state(state.clone(), access_log::log))
        .with_state(state)
}

async fn serve(state: AppState) -> anyhow::Result<()> {
    let cfg = state.cfg.clone();
    let listener = tokio::net::TcpListener::bind(&cfg.bind)
        .await
        .with_context(|| format!("binding {}", cfg.bind))?;
    // After binding, so a second server started by mistake stops before this.
    db::clear_interrupted_generations(&state.db).await?;
    if let Some(dir) = cfg.backup_dir.clone() {
        tokio::spawn(backup::nightly(state.db.clone(), dir, cfg.backup_keep_days));
    }
    tokio::spawn(content::translate_listening(state.clone()));
    tracing::info!("listening on http://{}", cfg.bind);
    let app = app(state).into_make_service_with_connect_info::<std::net::SocketAddr>();
    axum::serve(listener, app).with_graceful_shutdown(shutdown()).await?;
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("shutting down");
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "lingo_server=info,tower_http=warn".into()),
        )
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .init();
    let cfg = Config::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] | ["serve"] => serve(build_state(cfg).await?).await,
        ["check-outline"] => {
            let courses = content::load_courses(&cfg.outline_dir)?;
            for (lang, c) in &courses {
                let lessons: u32 = c.units.iter().map(|u| u.lesson_count()).sum();
                let words: usize = c.units.iter().map(|u| u.words.len()).sum();
                println!("{lang}: {} units, {lessons} lessons, {words} words", c.units.len());
            }
            Ok(())
        }
        ["draft-outline", rest @ ..] => {
            let db = db::connect(&cfg.db_path()).await?;
            let key = cfg.anthropic_api_key.clone().context("ANTHROPIC_API_KEY is not set")?;
            let llm = llm::Llm::new(key, cfg.anthropic_base_url.clone(), cfg.model.clone(), db)?;
            outline_draft::run(&llm, &cfg.outline_dir, rest).await
        }
        ["create-invite"] => {
            let db = db::connect(&cfg.db_path()).await?;
            println!("{}", admin::create_invite_code(&db).await?.code);
            Ok(())
        }
        ["reset-password", email, password] => {
            let db = db::connect(&cfg.db_path()).await?;
            let id: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
                .bind(email.trim().to_lowercase())
                .fetch_optional(&db)
                .await?;
            let Some(id) = id else {
                bail!("no user with email {email}")
            };
            admin::set_password(&db, id, password)
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?;
            println!("password updated; the user was logged out everywhere");
            Ok(())
        }
        ["make-admin", email] => {
            let db = db::connect(&cfg.db_path()).await?;
            let res = sqlx::query("UPDATE users SET is_admin = 1 WHERE email = ?")
                .bind(email.trim().to_lowercase())
                .execute(&db)
                .await?;
            if res.rows_affected() == 0 {
                bail!("no user with email {email}");
            }
            println!("{email} is now an admin");
            Ok(())
        }
        ["backup"] => {
            let dir = cfg.backup_dir.clone().context("LINGO_BACKUP_DIR is not set")?;
            let db = db::connect(&cfg.db_path()).await?;
            println!("{}", backup::run_once(&db, &dir, cfg.backup_keep_days).await?.display());
            Ok(())
        }
        _ => bail!(
            "usage: lingo-server [serve | check-outline | draft-outline LANG LEVEL UNITS WORDS | create-invite | reset-password EMAIL PASSWORD | make-admin EMAIL | backup]"
        ),
    }
}
