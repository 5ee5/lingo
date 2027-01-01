//! Admin-only API handlers.

use crate::auth::{AdminUser, check_password_rules, hash_password, new_invite_code};
use crate::content;
use crate::db::now_ms;
use crate::error::{AppError, AppResult};
use crate::handlers::{load_exercise, save_exercise};
use crate::state::AppState;
use axum::Json;
use axum::extract::{Path, State};
use lingo_core::api::{
    AdminUser as AdminUserRow, CostReport, CostRow, Invite, Ok as OkResp, PasswordReq, ReportItem, ReportReason,
};
use lingo_core::exercise::Exercise;
use sqlx::SqlitePool;

pub async fn create_invite_code(db: &SqlitePool) -> sqlx::Result<Invite> {
    let code = new_invite_code();
    let now = now_ms();
    sqlx::query("INSERT INTO invites (code, created_at) VALUES (?, ?)")
        .bind(&code)
        .bind(now)
        .execute(db)
        .await?;
    Ok(Invite {
        code,
        created_at: now,
        used_by: None,
        revoked: false,
    })
}

pub async fn list_invites(State(state): State<AppState>, _: AdminUser) -> AppResult<Json<Vec<Invite>>> {
    let rows: Vec<(String, i64, Option<String>, bool)> = sqlx::query_as(
        "SELECT i.code, i.created_at, u.email, i.revoked FROM invites i LEFT JOIN users u ON u.id = i.used_by
         ORDER BY i.created_at DESC",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(code, created_at, used_by, revoked)| Invite {
                code,
                created_at,
                used_by,
                revoked,
            })
            .collect(),
    ))
}

pub async fn create_invite(State(state): State<AppState>, _: AdminUser) -> AppResult<Json<Invite>> {
    Ok(Json(create_invite_code(&state.db).await?))
}

pub async fn revoke_invite(
    State(state): State<AppState>,
    _: AdminUser,
    Path(code): Path<String>,
) -> AppResult<Json<OkResp>> {
    let res = sqlx::query("UPDATE invites SET revoked = 1 WHERE code = ?")
        .bind(&code)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found("Invite"));
    }
    Ok(Json(OkResp { ok: true }))
}

pub async fn list_users(State(state): State<AppState>, _: AdminUser) -> AppResult<Json<Vec<AdminUserRow>>> {
    let rows: Vec<(i64, String, bool, i64, f64)> = sqlx::query_as(
        "SELECT u.id, u.email, u.is_admin, u.created_at, COALESCE(SUM(c.cost_usd), 0.0)
         FROM users u LEFT JOIN llm_calls c ON c.user_id = u.id GROUP BY u.id ORDER BY u.created_at",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, email, is_admin, created_at, llm_cost_usd)| AdminUserRow {
                id,
                email,
                is_admin,
                created_at,
                llm_cost_usd,
            })
            .collect(),
    ))
}

pub async fn set_password(db: &SqlitePool, user_id: i64, password: &str) -> AppResult<()> {
    check_password_rules(password)?;
    let hash = hash_password(password).await?;
    let res = sqlx::query("UPDATE users SET pw_hash = ? WHERE id = ?")
        .bind(hash)
        .bind(user_id)
        .execute(db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found("User"));
    }
    // Log the user out everywhere.
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn reset_password(
    State(state): State<AppState>,
    _: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<PasswordReq>,
) -> AppResult<Json<OkResp>> {
    set_password(&state.db, id, &req.password).await?;
    Ok(Json(OkResp { ok: true }))
}

async fn cost_rows(db: &SqlitePool, key_sql: &str, order: &str) -> sqlx::Result<Vec<CostRow>> {
    let sql = format!(
        "SELECT {key_sql} AS k, COUNT(*), COALESCE(SUM(c.input_tokens), 0), COALESCE(SUM(c.output_tokens), 0),
                COALESCE(SUM(c.cost_usd), 0.0)
         FROM llm_calls c LEFT JOIN users u ON u.id = c.user_id GROUP BY k ORDER BY {order}"
    );
    let rows: Vec<(String, i64, i64, i64, f64)> = sqlx::query_as(&sql).fetch_all(db).await?;
    Ok(rows
        .into_iter()
        .map(|(key, calls, i, o, cost)| CostRow {
            key,
            calls: calls as u32,
            input_tokens: i as u64,
            output_tokens: o as u64,
            cost_usd: cost,
        })
        .collect())
}

pub async fn costs(State(state): State<AppState>, _: AdminUser) -> AppResult<Json<CostReport>> {
    let by_user = cost_rows(&state.db, "COALESCE(u.email, 'shared')", "5 DESC").await?;
    let by_day = cost_rows(&state.db, "date(c.created_at / 1000, 'unixepoch')", "k DESC").await?;
    let by_purpose = cost_rows(&state.db, "c.purpose", "5 DESC").await?;
    let total_usd = by_purpose.iter().fold(0.0, |acc, r| acc + r.cost_usd);
    Ok(Json(CostReport {
        total_usd,
        by_user,
        by_day,
        by_purpose,
    }))
}

pub async fn list_reports(State(state): State<AppState>, _: AdminUser) -> AppResult<Json<Vec<ReportItem>>> {
    let rows: Vec<(i64, String, String, String, String, i64, String)> = sqlx::query_as(
        "SELECT r.id, e.data, e.lesson_key, r.reason, r.note, r.created_at, u.email
         FROM reports r JOIN exercises e ON e.id = r.exercise_id JOIN users u ON u.id = r.user_id
         WHERE r.resolved = 0 AND e.deleted = 0 ORDER BY r.created_at",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .filter_map(|(id, data, lesson_key, reason, note, created_at, reporter)| {
                Some(ReportItem {
                    id,
                    exercise: serde_json::from_str(&data).ok()?,
                    lesson_key,
                    reason: ReportReason::parse(&reason).unwrap_or(ReportReason::Other),
                    note,
                    reporter,
                    created_at,
                })
            })
            .collect(),
    ))
}

pub async fn dismiss_report(
    State(state): State<AppState>,
    _: AdminUser,
    Path(id): Path<i64>,
) -> AppResult<Json<OkResp>> {
    sqlx::query("UPDATE reports SET resolved = 1 WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(Json(OkResp { ok: true }))
}

async fn resolve_reports_for(db: &SqlitePool, exercise_id: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE reports SET resolved = 1 WHERE exercise_id = ?")
        .bind(exercise_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn update_exercise(
    State(state): State<AppState>,
    _: AdminUser,
    Path(id): Path<String>,
    Json(mut ex): Json<Exercise>,
) -> AppResult<Json<OkResp>> {
    let (old, _) = load_exercise(&state.db, &id).await?;
    if ex.id != id || ex.lang != old.lang {
        return Err(AppError::bad_request("The exercise id and language can't change."));
    }
    // New audio when the spoken text changed.
    if ex.audio_text != old.audio_text {
        ex.audio = None;
        if let (Some(tts), Some(text)) = (&state.tts, &ex.audio_text) {
            match tts.synthesize(ex.lang, text).await {
                Ok(a) => ex.audio = Some(a),
                Err(e) => tracing::warn!("audio for edited exercise failed: {e:#}"),
            }
        }
    }
    save_exercise(&state.db, &ex).await?;
    resolve_reports_for(&state.db, &id).await?;
    Ok(Json(OkResp { ok: true }))
}

pub async fn delete_exercise(
    State(state): State<AppState>,
    _: AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<OkResp>> {
    load_exercise(&state.db, &id).await?;
    sqlx::query("UPDATE exercises SET deleted = 1 WHERE id = ?")
        .bind(&id)
        .execute(&state.db)
        .await?;
    resolve_reports_for(&state.db, &id).await?;
    Ok(Json(OkResp { ok: true }))
}

pub async fn regenerate_exercise(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<OkResp>> {
    let (_, lesson_key) = load_exercise(&state.db, &id).await?;
    content::regenerate(&state, &lesson_key, Some(admin.id)).await?;
    Ok(Json(OkResp { ok: true }))
}
