//! Daily limits on the requests that cost the most to answer: disputes (a
//! Claude call) and speech scoring (time on the GPU). Counted per user and
//! UTC day.

use crate::db::now_ms;
use crate::error::{AppError, AppResult};
use axum::http::StatusCode;
use sqlx::SqlitePool;

const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Dispute,
    Speak,
}

impl Action {
    fn key(self) -> &'static str {
        match self {
            Action::Dispute => "dispute",
            Action::Speak => "speak",
        }
    }

    fn over_limit(self) -> &'static str {
        match self {
            Action::Dispute => "You've had as many answers checked as one day allows. Try again tomorrow.",
            Action::Speak => {
                "You've had as many recordings checked as one day allows. Try again tomorrow, or skip this one."
            }
        }
    }
}

/// Count one request against the user's limit for today, or refuse it with
/// 429 when the limit is used up. Call it right before the costly work:
/// counting first means requests sent at once can't slip past the limit, and
/// that failed attempts count too. A `limit` of 0 means no limit.
pub async fn take(db: &SqlitePool, user_id: i64, action: Action, limit: u32) -> AppResult<()> {
    take_on(db, user_id, action, limit, now_ms() / DAY_MS).await
}

async fn take_on(db: &SqlitePool, user_id: i64, action: Action, limit: u32, day: i64) -> AppResult<()> {
    if limit == 0 {
        return Ok(());
    }
    let res = sqlx::query(
        "INSERT INTO daily_usage (user_id, action, day, count) VALUES (?, ?, ?, 1)
         ON CONFLICT(user_id, action, day) DO UPDATE SET count = count + 1 WHERE count < ?",
    )
    .bind(user_id)
    .bind(action.key())
    .bind(day)
    .bind(limit)
    .execute(db)
    .await?;
    if res.rows_affected() == 0 {
        tracing::info!(user_id, action = action.key(), limit, "daily limit reached");
        return Err(AppError::new(StatusCode::TOO_MANY_REQUESTS, action.over_limit()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disputes::tests::{test_state, user};

    #[tokio::test]
    async fn counts_per_user_action_and_day() {
        let (state, _) = test_state().await;
        let db = &state.db;
        for _ in 0..2 {
            take_on(db, 1, Action::Dispute, 2, 100).await.unwrap();
        }
        let refused = take_on(db, 1, Action::Dispute, 2, 100).await.unwrap_err();
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        take_on(db, 1, Action::Speak, 2, 100).await.unwrap();
        take_on(db, 2, Action::Dispute, 2, 100).await.unwrap();
        take_on(db, 1, Action::Dispute, 2, 101).await.unwrap();
        take_on(db, 1, Action::Dispute, 0, 100).await.unwrap();
    }

    #[tokio::test]
    async fn requests_at_once_cannot_pass_the_limit() {
        let (state, _) = test_state().await;
        let tries: Vec<_> = (0..20)
            .map(|_| {
                let db = state.db.clone();
                tokio::spawn(async move { take_on(&db, 1, Action::Speak, 5, 100).await.is_ok() })
            })
            .collect();
        let mut passed = 0;
        for t in tries {
            passed += t.await.unwrap() as u32;
        }
        assert_eq!(passed, 5);
    }

    #[tokio::test]
    async fn speaking_is_limited() {
        use axum::extract::{Path, State};
        let (mut state, _) = test_state().await;
        std::sync::Arc::make_mut(&mut state.cfg).speak_daily_limit = 1;
        // No ffmpeg there, so scoring a recording fails once it's let through.
        state.speech = Some(crate::speech::Speech::new("http://127.0.0.1:1", "/nonexistent/ffmpeg"));
        let mut ex = crate::disputes::tests::listening(&state).await;
        ex.kind = lingo_core::exercise::Kind::ListenRepeat;
        crate::handlers::save_exercise(&state.db, &ex).await.unwrap();
        let speak = |id: i64, bytes: usize| {
            let audio = axum::body::Bytes::from(vec![0u8; bytes]);
            let (state, ex) = (state.clone(), ex.id.clone());
            async move {
                let resp = crate::handlers::speak(State(state), user(id), Path(ex), audio).await;
                resp.unwrap_err().status
            }
        };
        // An empty recording is turned away without using up the limit.
        assert_eq!(speak(1, 10).await, StatusCode::BAD_REQUEST);
        assert_eq!(speak(1, 2000).await, StatusCode::BAD_GATEWAY);
        assert_eq!(speak(1, 2000).await, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(speak(2, 2000).await, StatusCode::BAD_GATEWAY);
    }
}
