use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use lingo_core::api::ApiError;

/// An error returned from a handler as `{"error": "..."}`.
#[derive(Debug)]
pub struct AppError {
    pub status: StatusCode,
    pub message: String,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> AppError {
        AppError {
            status,
            message: message.into(),
        }
    }
    pub fn bad_request(message: impl Into<String>) -> AppError {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    pub fn unauthorized() -> AppError {
        Self::new(StatusCode::UNAUTHORIZED, "Please log in again.")
    }
    pub fn forbidden() -> AppError {
        Self::new(StatusCode::FORBIDDEN, "Admins only.")
    }
    pub fn not_found(what: &str) -> AppError {
        Self::new(StatusCode::NOT_FOUND, format!("{what} not found"))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.status, Json(ApiError { error: self.message })).into_response()
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> AppError {
        tracing::error!("database error: {e}");
        AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "Database error")
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> AppError {
        tracing::error!("internal error: {e:#}");
        AppError::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal error")
    }
}
