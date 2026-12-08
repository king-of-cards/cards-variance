use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use axum::{
    extract::{FromRequestParts, State},
    http::{header::AUTHORIZATION, request::Parts},
    Json,
};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::ApiError;
use crate::AppState;

// ---------- What the frontend sends ----------

#[derive(Deserialize)]
pub struct RegisterRequest {
    name: String,
    email: String,
    password: String,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    email: String,
    password: String,
}

// ---------- What we send back ----------

// A user, as stored in the database. FromRow lets sqlx fill it from a query.
// The password hash is never included here, so it's never sent out.
#[derive(Serialize, sqlx::FromRow)]
pub struct User {
    id: i64,
    name: String,
    email: String,
    created_at: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    token: String,
    user: User,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct UploadSummary {
    original_name: String,
    size_bytes: i64,
    uploaded_at: String,
}

#[derive(Serialize)]
pub struct DashboardResponse {
    user: User,
    upload_count: i64,
    total_bytes: i64,
    recent_uploads: Vec<UploadSummary>,
}

// ---------- The login token (JWT) ----------

// What's stored inside the token. "sub" (subject) is the user's id.
// "exp" (expiry) is when the token stops working, in seconds since 1970.
#[derive(Serialize, Deserialize)]
struct Claims {
    sub: String,
    exp: u64,
}

fn create_token(user_id: i64, state: &AppState) -> Result<String, ApiError> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let claims = Claims {
        sub: user_id.to_string(),
        exp: now + state.jwt_expiry_hours * 60 * 60, // JWT_EXPIRY_HOURS from .env
    };
    let key = EncodingKey::from_secret(state.jwt_secret.as_bytes()).map_err(ApiError::internal)?;
    encode(&Header::default(), &claims, &key).map_err(ApiError::internal)
}

// Loads one user by id (without the password hash).
// DATE_FORMAT turns MySQL's date into text like "2026-12-04 13:07:00".
async fn find_user(state: &AppState, id: i64) -> Result<Option<User>, ApiError> {
    let user = sqlx::query_as(
        "SELECT id, name, email, DATE_FORMAT(created_at, '%Y-%m-%d %H:%i:%s') AS created_at
         FROM users WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    Ok(user)
}

// ---------- Handlers ----------

// POST /register
pub async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let name = body.name.trim().to_string();
    let email = body.email.trim().to_lowercase();

    // Same checks as the frontend. The backend must check too,
    // because anyone can send requests without using our frontend.
    if name.is_empty() {
        return Err(ApiError::bad_request("Enter your full name."));
    }
    if !email.contains('@') {
        return Err(ApiError::bad_request("Enter a valid email address."));
    }
    if body.password.len() < 8 {
        return Err(ApiError::bad_request("Use at least 8 characters for the password."));
    }

    // Is this email already registered?
    let existing: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.db)
        .await?;
    if existing.is_some() {
        return Err(ApiError::conflict("An account with this email already exists. Log in instead."));
    }

    // Never store the real password. Store a one-way "hash" of it instead.
    let password_hash = Argon2::default()
        .hash_password(body.password.as_bytes())
        .map_err(ApiError::internal)?
        .to_string();

    // Save the user. MySQL tells us the new row's id.
    let result = sqlx::query("INSERT INTO users (name, email, password_hash) VALUES (?, ?, ?)")
        .bind(&name)
        .bind(&email)
        .bind(&password_hash)
        .execute(&state.db)
        .await?;
    let new_id = result.last_insert_id() as i64;

    let user = find_user(&state, new_id)
        .await?
        .ok_or_else(|| ApiError::internal("New user not found after saving"))?;

    println!("New user registered: {}", user.email);

    // Log them in straight away by giving them a token
    let token = create_token(user.id, &state)?;
    Ok(Json(AuthResponse { token, user }))
}

// POST /login
pub async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let email = body.email.trim().to_lowercase();

    // The same message for "no such email" and "wrong password",
    // so nobody can use this form to find out who has an account.
    let wrong = || ApiError::unauthorized("Email or password is incorrect.");

    // Look up the user and their stored password hash
    let row: Option<(i64, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE email = ?")
            .bind(&email)
            .fetch_optional(&state.db)
            .await?;
    let (user_id, password_hash) = row.ok_or_else(wrong)?;

    // Check the typed password against the stored hash
    let parsed_hash = PasswordHash::new(&password_hash).map_err(ApiError::internal)?;
    Argon2::default()
        .verify_password(body.password.as_bytes(), &parsed_hash)
        .map_err(|_| wrong())?;

    let user = find_user(&state, user_id)
        .await?
        .ok_or_else(|| ApiError::internal("User not found after login"))?;

    let token = create_token(user.id, &state)?;
    Ok(Json(AuthResponse { token, user }))
}

// GET /dashboard (login needed)
// Because "auth: AuthUser" is an input, Axum checks the token before this runs.
pub async fn dashboard(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<DashboardResponse>, ApiError> {
    let user = find_user(&state, auth.user_id)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Your account wasn't found. Log in again."))?;

    let (upload_count, total_bytes): (i64, i64) = sqlx::query_as(
        // In MySQL, SUM gives a decimal number, so CAST turns it back into a whole number
        "SELECT COUNT(*), CAST(COALESCE(SUM(size_bytes), 0) AS SIGNED) FROM uploads WHERE user_id = ?",
    )
    .bind(auth.user_id)
    .fetch_one(&state.db)
    .await?;

    let recent_uploads: Vec<UploadSummary> = sqlx::query_as(
        "SELECT original_name, size_bytes,
                DATE_FORMAT(uploaded_at, '%Y-%m-%d %H:%i:%s') AS uploaded_at
         FROM uploads
         WHERE user_id = ? ORDER BY id DESC LIMIT 5",
    )
    .bind(auth.user_id)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(DashboardResponse { user, upload_count, total_bytes, recent_uploads }))
}

// ---------- The "must be logged in" check ----------

// Any handler that takes an AuthUser input only runs for logged-in users.
pub struct AuthUser {
    pub user_id: i64,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let not_logged_in = || ApiError::unauthorized("You're not logged in. Log in and try again.");

        // The frontend sends:  Authorization: Bearer <token>
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(not_logged_in)?;
        let token = header.strip_prefix("Bearer ").ok_or_else(not_logged_in)?;

        // Check the token's signature and expiry
        let key = DecodingKey::from_secret(state.jwt_secret.as_bytes()).map_err(ApiError::internal)?;
        let data = decode::<Claims>(token, &key, &Validation::default())
        .map_err(|_| ApiError::unauthorized("Your session has expired. Log in again."))?;

        let user_id = data.claims.sub.parse::<i64>().map_err(|_| not_logged_in())?;
        Ok(AuthUser { user_id })
    }
}