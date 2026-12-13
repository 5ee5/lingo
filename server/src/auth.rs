use crate::db::now_ms;
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use argon2::password_hash::SaltString;
use argon2::password_hash::rand_core::OsRng;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::Json;
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use lingo_core::api::{AuthResp, LoginReq, MIN_PASSWORD_LEN, Ok as OkResp, RegisterReq, UserInfo};
use rand::Rng;
use sha2::{Digest, Sha256};

const SESSION_DAYS: i64 = 90;

/// A real hash to verify against when the email doesn't exist.
static DUMMY_HASH: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| hash_password("not-a-real-password").unwrap_or_default());
const DAY_MS: i64 = 86_400_000;

/// The logged-in user, extracted from `Authorization: Bearer <token>`.
#[derive(Clone, Debug)]
pub struct AuthUser {
    pub id: i64,
    pub email: String,
    pub is_admin: bool,
}

/// Like `AuthUser`, but rejects non-admins.
pub struct AdminUser(pub AuthUser);

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("hashing password: {e}"))
}

fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
        .unwrap_or(false)
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn new_token() -> String {
    let bytes: [u8; 32] = rand::rng().random();
    hex::encode(bytes)
}

pub fn check_password_rules(password: &str) -> AppResult<()> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(AppError::bad_request(format!(
            "Password must be at least {MIN_PASSWORD_LEN} characters."
        )));
    }
    Ok(())
}

fn normalize_email(email: &str) -> AppResult<String> {
    let email = email.trim().to_lowercase();
    if email.len() < 3 || !email.contains('@') || email.contains(char::is_whitespace) {
        return Err(AppError::bad_request("Please enter a valid email address."));
    }
    Ok(email)
}

async fn create_session(state: &AppState, user: AuthUser) -> AppResult<AuthResp> {
    let token = new_token();
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(token_hash(&token))
        .bind(user.id)
        .bind(now_ms() + SESSION_DAYS * DAY_MS)
        .execute(&state.db)
        .await?;
    Ok(AuthResp {
        token,
        user: UserInfo {
            id: user.id,
            email: user.email,
            is_admin: user.is_admin,
        },
    })
}

pub async fn register(State(state): State<AppState>, Json(req): Json<RegisterReq>) -> AppResult<Json<AuthResp>> {
    let email = normalize_email(&req.email)?;
    check_password_rules(&req.password)?;
    let pw_hash = hash_password(&req.password)?;

    let mut tx = state.db.begin().await?;
    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    let is_admin = user_count == 0;
    let invite = req
        .invite
        .as_deref()
        .map(|c| c.trim().to_uppercase())
        .filter(|c| !c.is_empty());
    if !is_admin {
        let Some(code) = &invite else {
            return Err(AppError::bad_request("An invite code is required."));
        };
        let valid: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM invites WHERE code = ? AND revoked = 0 AND used_by IS NULL")
                .bind(code)
                .fetch_optional(&mut *tx)
                .await?;
        if valid.is_none() {
            return Err(AppError::bad_request("That invite code is invalid or already used."));
        }
    }
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_some() {
        return Err(AppError::bad_request("An account with that email already exists."));
    }
    let id: i64 =
        sqlx::query_scalar("INSERT INTO users (email, pw_hash, is_admin, created_at) VALUES (?, ?, ?, ?) RETURNING id")
            .bind(&email)
            .bind(&pw_hash)
            .bind(is_admin)
            .bind(now_ms())
            .fetch_one(&mut *tx)
            .await?;
    if let (false, Some(code)) = (is_admin, &invite) {
        sqlx::query("UPDATE invites SET used_by = ? WHERE code = ?")
            .bind(id)
            .bind(code)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    tracing::info!(email, is_admin, "registered");
    Ok(Json(create_session(&state, AuthUser { id, email, is_admin }).await?))
}

pub async fn login(State(state): State<AppState>, Json(req): Json<LoginReq>) -> AppResult<Json<AuthResp>> {
    let email = req.email.trim().to_lowercase();
    let row: Option<(i64, String, bool)> = sqlx::query_as("SELECT id, pw_hash, is_admin FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.db)
        .await?;
    let Some((id, hash, is_admin)) = row else {
        // Spend comparable time so missing accounts aren't revealed by timing.
        let _ = verify_password(&req.password, &DUMMY_HASH);
        return Err(AppError::bad_request("Wrong email or password."));
    };
    if !verify_password(&req.password, &hash) {
        return Err(AppError::bad_request("Wrong email or password."));
    }
    Ok(Json(create_session(&state, AuthUser { id, email, is_admin }).await?))
}

pub async fn logout(State(state): State<AppState>, parts: BearerToken) -> AppResult<Json<OkResp>> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash(&parts.0))
        .execute(&state.db)
        .await?;
    Ok(Json(OkResp { ok: true }))
}

pub async fn me(user: AuthUser) -> Json<UserInfo> {
    Json(UserInfo {
        id: user.id,
        email: user.email,
        is_admin: user.is_admin,
    })
}

/// The raw bearer token.
pub struct BearerToken(pub String);

impl<S: Send + Sync> FromRequestParts<S> for BearerToken {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|t| BearerToken(t.trim().to_string()))
            .ok_or_else(AppError::unauthorized)
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let BearerToken(token) = BearerToken::from_request_parts(parts, state).await?;
        let hash = token_hash(&token);
        let now = now_ms();
        let row: Option<(i64, String, bool, i64)> = sqlx::query_as(
            "SELECT u.id, u.email, u.is_admin, s.expires_at FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?",
        )
        .bind(&hash)
        .fetch_optional(&state.db)
        .await?;
        let Some((id, email, is_admin, expires_at)) = row else {
            return Err(AppError::unauthorized());
        };
        if expires_at < now {
            sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
                .bind(&hash)
                .execute(&state.db)
                .await?;
            return Err(AppError::unauthorized());
        }
        // Sliding expiry, refreshed at most once a day.
        if expires_at < now + (SESSION_DAYS - 1) * DAY_MS {
            sqlx::query("UPDATE sessions SET expires_at = ? WHERE token_hash = ?")
                .bind(now + SESSION_DAYS * DAY_MS)
                .bind(&hash)
                .execute(&state.db)
                .await?;
        }
        Ok(AuthUser { id, email, is_admin })
    }
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        if !user.is_admin {
            return Err(AppError::forbidden());
        }
        Ok(AdminUser(user))
    }
}

/// Invite codes like `K7QF-2MXP-9D4H`, without ambiguous characters.
pub fn new_invite_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rng();
    let chars: Vec<char> = (0..12)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect();
    chars
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}
