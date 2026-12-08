use axum::{
    extract::{Multipart, State},
    Json,
};
use serde::Serialize;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::AppState;

// Folder where uploaded files are saved (created automatically)
const UPLOAD_DIR: &str = "uploads";

// Only these file types are accepted: card images and card data files
const ALLOWED_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "webp", "csv", "xlsx"];

// Biggest upload allowed in one request: 25 MB
pub const MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;

#[derive(Serialize)]
pub struct UploadedFile {
    original_name: String,
    saved_as: String,
    size_bytes: usize,
}

#[derive(Serialize)]
pub struct UploadResponse {
    message: String,
    files: Vec<UploadedFile>,
}

// POST /upload (login needed)
pub async fn upload(
    State(state): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> Result<Json<UploadResponse>, ApiError> {
    tokio::fs::create_dir_all(UPLOAD_DIR)
        .await
        .map_err(ApiError::internal)?;

    let mut saved_files = Vec::new();

    // Each file in the upload is one "field". Go through them one by one.
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Couldn't read the upload: {e}")))?
    {
        let original_name = match field.file_name() {
            Some(name) => name.to_string(),
            None => continue, // not a file, skip it
        };

        let extension = Path::new(&original_name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_lowercase();

        if !ALLOWED_EXTENSIONS.contains(&extension.as_str()) {
            return Err(ApiError::bad_request(format!(
                "{original_name} wasn't uploaded. Use JPG, PNG, WEBP, CSV or XLSX files."
            )));
        }

        let data = field
            .bytes()
            .await
            .map_err(|e| ApiError::bad_request(format!("Couldn't read {original_name}: {e}")))?;

        // Unique, safe name: <time in milliseconds>_<cleaned name>
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
        let saved_as = format!("{timestamp}_{}", safe_file_name(&original_name));

        tokio::fs::write(Path::new(UPLOAD_DIR).join(&saved_as), &data)
            .await
            .map_err(ApiError::internal)?;

        // Remember who uploaded it, so the dashboard can show it
        sqlx::query(
            "INSERT INTO uploads (user_id, original_name, saved_as, size_bytes) VALUES (?, ?, ?, ?)",
        )
        .bind(auth.user_id)
        .bind(&original_name)
        .bind(&saved_as)
        .bind(data.len() as i64)
        .execute(&state.db)
        .await?;

        println!("User {} saved {saved_as} ({} bytes)", auth.user_id, data.len());

        saved_files.push(UploadedFile {
            original_name,
            saved_as,
            size_bytes: data.len(),
        });
    }

    if saved_files.is_empty() {
        return Err(ApiError::bad_request("No files received. Choose at least one file."));
    }

    Ok(Json(UploadResponse {
        message: format!("Uploaded {} file(s).", saved_files.len()),
        files: saved_files,
    }))
}

// Removes folder paths and unusual characters from a file name,
// so nobody can save files outside the uploads folder.
fn safe_file_name(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");

    base.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect()
}