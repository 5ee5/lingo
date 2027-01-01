//! Logging in and registering over HTTP, as clients do. The tests connect
//! from 127.0.0.1, a trusted proxy by default, and so can say with
//! `CF-Connecting-IP` which address they come from.

use crate::disputes::tests::test_state;
use crate::state::AppState;
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PASSWORD: &str = "the right password";
const HOME: &str = "198.51.100.1";

struct Server {
    url: String,
    http: reqwest::Client,
    state: AppState,
}

impl Server {
    /// A server allowing 6 failures per address and 3 per account.
    async fn start() -> Server {
        Server::with(|cfg| {
            cfg.auth_address_limit = 6;
            cfg.auth_account_limit = 3;
        })
        .await
    }

    async fn with(configure: impl FnOnce(&mut crate::config::Config)) -> Server {
        let (mut state, _) = test_state().await;
        configure(Arc::make_mut(&mut state.cfg));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = crate::app(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await });
        Server {
            url,
            http: reqwest::Client::new(),
            state,
        }
    }

    async fn post(&self, path: &str, from: &str, body: serde_json::Value) -> (u16, String) {
        let request = self.http.post(format!("{}/api/auth/{path}", self.url)).json(&body);
        let resp = request.header("cf-connecting-ip", from).send().await.unwrap();
        (resp.status().as_u16(), resp.text().await.unwrap())
    }

    async fn login(&self, from: &str, email: &str, password: &str) -> u16 {
        let body = json!({"email": email, "password": password});
        self.post("login", from, body).await.0
    }

    async fn register(&self, from: &str, email: &str, invite: Option<&str>) -> (u16, String) {
        let body = json!({"email": email, "password": PASSWORD, "invite": invite});
        self.post("register", from, body).await
    }

    async fn invite(&self) -> String {
        crate::admin::create_invite_code(&self.state.db).await.unwrap().code
    }

    /// An account registered from `HOME`.
    async fn account(&self, email: &str) {
        let (status, body) = self.register(HOME, email, Some(&self.invite().await)).await;
        assert_eq!(status, 200, "{body}");
    }
}

#[tokio::test]
async fn one_address_cannot_guess_forever() {
    let server = Server::start().await;
    for i in 0..6 {
        assert_eq!(
            server.login("203.0.113.1", &format!("a{i}@example.com"), "guess").await,
            400
        );
    }
    assert_eq!(server.login("203.0.113.1", "b@example.com", "guess").await, 429);
    assert_eq!(server.login("203.0.113.2", "b@example.com", "guess").await, 400);
}

/// Whether or not the account exists, so the limit doesn't tell.
#[tokio::test]
async fn one_account_cannot_be_guessed_from_many_addresses() {
    let server = Server::start().await;
    server.account("ana@example.com").await;
    for email in ["ana@example.com", "nobody@example.com"] {
        for i in 0..3 {
            assert_eq!(server.login(&format!("203.0.113.{i}"), email, "guess").await, 400);
        }
        assert_eq!(server.login("203.0.113.9", email, "guess").await, 429);
    }
}

#[tokio::test]
async fn guesses_sent_at_once_are_all_counted() {
    let server = Arc::new(Server::start().await);
    let tries: Vec<_> = (0..12)
        .map(|i| {
            let server = server.clone();
            tokio::spawn(async move {
                server
                    .login(&format!("203.0.113.{i}"), "ana@example.com", "guess")
                    .await
            })
        })
        .collect();
    let mut answered = 0;
    for t in tries {
        answered += (t.await.unwrap() == 400) as u32;
    }
    assert_eq!(answered, 3);
}

#[tokio::test]
async fn attackers_cannot_lock_out_the_owner() {
    let server = Server::start().await;
    server.account("ana@example.com").await;
    for i in 0..10 {
        server
            .login(&format!("203.0.113.{i}"), "ana@example.com", "guess")
            .await;
    }
    assert_eq!(server.login("203.0.113.99", "ana@example.com", PASSWORD).await, 429);
    assert_eq!(server.login(HOME, "ana@example.com", PASSWORD).await, 200);
    // An address the owner has used gets a limit of its own, not a free pass.
    for _ in 0..3 {
        assert_eq!(server.login(HOME, "ana@example.com", "guess").await, 400);
    }
    assert_eq!(server.login(HOME, "ana@example.com", PASSWORD).await, 429);
}

#[tokio::test]
async fn using_the_app_from_an_address_makes_it_known() {
    let server = Server::start().await;
    server.account("ana@example.com").await;
    let body = json!({"email": "ana@example.com", "password": PASSWORD});
    let (_, body) = server.post("login", HOME, body).await;
    let token = serde_json::from_str::<serde_json::Value>(&body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    // A session is renewed once a day.
    sqlx::query("UPDATE sessions SET expires_at = expires_at - 2 * 86400000")
        .execute(&server.state.db)
        .await
        .unwrap();
    let me = server.http.get(format!("{}/api/me", server.url)).bearer_auth(token);
    let me = me.header("cf-connecting-ip", "198.51.100.77").send().await.unwrap();
    assert_eq!(me.status(), 200);
    for i in 0..4 {
        server
            .login(&format!("203.0.113.{i}"), "ana@example.com", "guess")
            .await;
    }
    assert_eq!(server.login("198.51.100.77", "ana@example.com", PASSWORD).await, 200);
}

#[tokio::test]
async fn logging_in_does_not_use_up_the_limits() {
    let server = Server::start().await;
    server.account("ana@example.com").await;
    for _ in 0..8 {
        assert_eq!(server.login("203.0.113.1", "ana@example.com", PASSWORD).await, 200);
    }
}

#[tokio::test]
async fn zero_means_no_limit() {
    let server = Server::with(|cfg| {
        cfg.auth_address_limit = 0;
        cfg.auth_account_limit = 0;
    })
    .await;
    for _ in 0..12 {
        assert_eq!(server.login(HOME, "ana@example.com", "guess").await, 400);
    }
}

#[tokio::test]
async fn the_header_is_ignored_from_anyone_but_a_trusted_proxy() {
    let server = Server::with(|cfg| {
        cfg.auth_address_limit = 6;
        cfg.trusted_proxies = vec![];
    })
    .await;
    for i in 0..6 {
        let email = format!("a{i}@example.com");
        assert_eq!(server.login(&format!("203.0.113.{i}"), &email, "guess").await, 400);
    }
    assert_eq!(server.login("203.0.113.99", "b@example.com", "guess").await, 429);
}

#[tokio::test]
async fn registering_is_limited() {
    let server = Server::start().await;
    for i in 0..6 {
        let (status, body) = server
            .register("203.0.113.1", &format!("a{i}@example.com"), Some("WRONG"))
            .await;
        assert_eq!(status, 400, "{body}");
    }
    let invite = server.invite().await;
    let register = |from: &'static str, email: &'static str| server.register(from, email, Some(&invite));
    assert_eq!(register("203.0.113.1", "b@example.com").await.0, 429);

    for i in 0..3 {
        server
            .register(&format!("203.0.113.1{i}"), "ana@example.com", Some("WRONG"))
            .await;
    }
    assert_eq!(register("203.0.113.2", "ana@example.com").await.0, 429);
    // That says nothing about logging in, or about other accounts.
    assert_eq!(server.login("203.0.113.2", "ana@example.com", "guess").await, 400);
    assert_eq!(register("203.0.113.2", "b@example.com").await.0, 200);
}

/// How long hashing one password takes here.
fn hash_time() -> Duration {
    let start = Instant::now();
    crate::auth::hash_now("some password").unwrap();
    start.elapsed()
}

#[tokio::test]
async fn a_bad_invite_is_refused_before_hashing() {
    let server = Server::start().await;
    let used = server.invite().await;
    assert_eq!(server.register(HOME, "ana@example.com", Some(&used)).await.0, 200);
    let hash = hash_time();
    for (invite, message) in [
        (None, "required"),
        (Some("WRONG"), "invalid"),
        (Some(used.as_str()), "invalid"),
    ] {
        let start = Instant::now();
        let (status, body) = server.register(HOME, "bea@example.com", invite).await;
        let took = start.elapsed();
        assert_eq!(status, 400);
        assert!(body.contains(message), "{body}");
        assert!(took < hash / 2, "took {took:?}; one hash takes {hash:?}");
    }
}

#[tokio::test]
async fn an_invite_works_once_even_when_used_at_once() {
    let server = Arc::new(Server::start().await);
    let invite = server.invite().await;
    let tries: Vec<_> = (0..4)
        .map(|i| {
            let (server, invite) = (server.clone(), invite.clone());
            tokio::spawn(async move {
                server
                    .register(HOME, &format!("a{i}@example.com"), Some(&invite))
                    .await
                    .0
            })
        })
        .collect();
    let mut statuses = Vec::new();
    for t in tries {
        statuses.push(t.await.unwrap());
    }
    statuses.sort();
    assert_eq!(statuses, [200, 400, 400, 400]);
}

/// This test's runtime has a single thread, so anything that hashes on it
/// stops everything else for as long as the hash takes.
#[tokio::test]
async fn hashing_does_not_hold_up_other_requests() {
    let server = Server::start().await;
    server.account("ana@example.com").await;
    let invite = server.invite().await;
    let hash = hash_time();
    let longest_pause = tokio::spawn(async {
        let (mut longest, mut last) = (Duration::ZERO, Instant::now());
        for _ in 0.. {
            tokio::time::sleep(Duration::from_millis(1)).await;
            longest = longest.max(last.elapsed());
            last = Instant::now();
            if STOP.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
        }
        longest
    });
    static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    assert_eq!(server.login(HOME, "ana@example.com", PASSWORD).await, 200);
    assert_eq!(server.login(HOME, "nobody@example.com", PASSWORD).await, 400);
    assert_eq!(server.register(HOME, "bea@example.com", Some(&invite)).await.0, 200);
    crate::admin::set_password(&server.state.db, 1, PASSWORD).await.unwrap();
    STOP.store(true, std::sync::atomic::Ordering::SeqCst);
    let pause = longest_pause.await.unwrap();
    assert!(pause < hash / 2, "paused for {pause:?}; one hash takes {hash:?}");
}

#[tokio::test]
async fn the_first_account_is_the_admin_and_needs_no_invite() {
    let server = Server::start().await;
    sqlx::query("DELETE FROM users")
        .execute(&server.state.db)
        .await
        .unwrap();
    let (status, body) = server.register(HOME, "ana@example.com", None).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"is_admin\":true"), "{body}");
    assert_eq!(server.register(HOME, "bea@example.com", None).await.0, 400);
}
