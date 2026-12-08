use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;

// One error type for the whole backend.
// It's always sent to the frontend as JSON: { "error": "message" }
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    // 400: the request has a problem the user can fix
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self { status: StatusCode::BAD_REQUEST, message: message.into() }
    }

    // 401: not logged in, or wrong email/password
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self { status: StatusCode::UNAUTHORIZED, message: message.into() }
    }

    // 404: the thing asked for doesn't exist (e.g. an unknown SKU)
    pub fn not_found(message: impl Into<String>) -> Self {
        Self { status: StatusCode::NOT_FOUND, message: message.into() }
    }

    // 409: conflicts with existing data (e.g. email already registered)
    pub fn conflict(message: impl Into<String>) -> Self {
        Self { status: StatusCode::CONFLICT, message: message.into() }
    }

    // 500: something broke on the server. The details are printed in the
    // terminal, and the user sees a general message.
    pub fn internal(details: impl std::fmt::Display) -> Self {
        eprintln!("Server error: {details}");
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "Something went wrong on the server. Try again.".to_string(),
        }
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

// Tells Axum how to turn an ApiError into an HTTP response
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ErrorBody { error: self.message })).into_response()
    }
}

// Lets us use "?" on database errors: they become 500 errors automatically
impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        ApiError::internal(err)
    }
}