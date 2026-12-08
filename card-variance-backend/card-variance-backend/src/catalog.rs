// The card catalogue: your SKUs, their images, and their fingerprints.
//
// Two ways to add cards (both need login):
//   POST /catalog/import   a CSV or XLSX list: sku, image_url (+ optional
//                          name, height, width, weight, gsm, size, colour,
//                          design columns). "Image link" also works as a name. Images are
//                          downloaded and fingerprinted in the background.
//   POST /catalog/images   card image files. The file name is the SKU,
//                          e.g. KC-1042.jpg becomes SKU "KC-1042".
//
// Other routes:
//   GET    /catalog/status       progress of the current import + counts
//   GET    /catalog/cards        every card with its status (for the admin table)
//   DELETE /catalog/cards/{sku}  remove a card
//
// All "ready" cards are also kept in memory (AppState.catalog), so searches
// never have to touch the database. 700 cards take well under 10 MB.

use axum::{
    extract::{Multipart, Path as UrlPath, State},
    Json,
};
use calamine::{Reader, Xlsx};
use futures::{stream, StreamExt};
use serde::Serialize;
use sqlx::MySqlPool;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::features::{self, Features};
use crate::fetch;
use crate::AppState;

// Folder for card images uploaded as files (served at /catalog-images/...)
pub const CATALOG_IMAGE_DIR: &str = "uploads/catalog";

// How many images to download at the same time during an import
const DOWNLOADS_AT_ONCE: usize = 8;

// ---------- In-memory catalogue ----------

#[derive(Clone)]
pub struct CardMeta {
    pub sku: String,
    pub name: Option<String>,
    pub image_url: String,
    pub size_label: Option<String>,
    pub color_label: Option<String>,
    pub design_label: Option<String>,
    pub height_cm: Option<f64>,
    pub width_cm: Option<f64>,
    pub weight_g: Option<f64>,
    pub gsm: Option<String>, // "190", or "300,270" when a card uses two papers
}

// The columns every query that loads a card's details selects, in this order.
// A macro (not a const) so it can be joined into fixed SQL text with concat!,
// which sqlx accepts as safe.
macro_rules! meta_columns {
    () => {
        "sku, name, image_url, size_label, color_label, design_label, height_cm, width_cm, weight_g, gsm"
    };
}

type MetaRow = (
    String, Option<String>, String, Option<String>, Option<String>, Option<String>,
    Option<f64>, Option<f64>, Option<f64>, Option<String>,
);

fn meta_from_row(r: MetaRow) -> CardMeta {
    CardMeta {
        sku: r.0,
        name: r.1,
        image_url: r.2,
        size_label: r.3,
        color_label: r.4,
        design_label: r.5,
        height_cm: r.6,
        width_cm: r.7,
        weight_g: r.8,
        gsm: r.9,
    }
}

#[derive(sqlx::FromRow)]
struct MetaRowWithFeatures {
    sku: String,
    name: Option<String>,
    image_url: String,
    size_label: Option<String>,
    color_label: Option<String>,
    design_label: Option<String>,
    height_cm: Option<f64>,
    width_cm: Option<f64>,
    weight_g: Option<f64>,
    gsm: Option<String>,
    features: Option<String>,
}

impl MetaRowWithFeatures {
    fn split(self) -> (MetaRow, Option<String>) {
        (
            (
                self.sku, self.name, self.image_url, self.size_label, self.color_label,
                self.design_label, self.height_cm, self.width_cm, self.weight_g, self.gsm,
            ),
            self.features,
        )
    }
}

async fn load_meta(db: &MySqlPool, sku: &str) -> Result<CardMeta, ApiError> {
    let row: MetaRow = sqlx::query_as(concat!("SELECT ", meta_columns!(), " FROM cards WHERE sku = ?"))
        .bind(sku)
        .fetch_one(db)
        .await?;
    Ok(meta_from_row(row))
}

#[derive(Clone)]
pub struct CatalogCard {
    pub meta: CardMeta,
    pub features: Features,
}

#[derive(Clone, Default, Serialize)]
pub struct ImportStatus {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub failed: usize,
    pub started_at: Option<u64>, // seconds since 1970
    pub finished_at: Option<u64>,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

// ---------- Database ----------

pub async fn create_table(db: &MySqlPool) {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS cards (
            id            BIGINT AUTO_INCREMENT PRIMARY KEY,
            sku           VARCHAR(100) NOT NULL UNIQUE,
            name          VARCHAR(255) NULL,
            image_url     VARCHAR(2048) NOT NULL,
            size_label    VARCHAR(100) NULL,
            color_label   VARCHAR(100) NULL,
            design_label  VARCHAR(100) NULL,
            height_cm     DOUBLE NULL,
            width_cm      DOUBLE NULL,
            weight_g      DOUBLE NULL,
            gsm           VARCHAR(50) NULL,
            status        VARCHAR(20) NOT NULL DEFAULT 'pending',
            error         VARCHAR(500) NULL,
            features      LONGTEXT NULL,
            created_at    DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at    DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(db)
    .await
    .expect("Couldn't create the cards table");

    // Tables made by the first version don't have the measurement columns yet
    for (column, kind) in [
        ("height_cm", "DOUBLE NULL"),
        ("width_cm", "DOUBLE NULL"),
        ("weight_g", "DOUBLE NULL"),
        ("gsm", "VARCHAR(50) NULL"),
    ] {
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM information_schema.COLUMNS
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'cards' AND COLUMN_NAME = ?",
        )
        .bind(column)
        .fetch_one(db)
        .await
        .expect("Couldn't check the cards table");
        if exists == 0 {
            // column and kind come from the fixed list above, never from users
            sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE cards ADD COLUMN {column} {kind}")))
                .execute(db)
                .await
                .expect("Couldn't add a column to the cards table");
        }
    }
}

// Loads every ready card into memory. Called at start-up and after imports.
pub async fn reload_index(state: &AppState) -> Result<usize, ApiError> {
    let rows: Vec<(MetaRow, Option<String>)> = sqlx::query_as::<_, MetaRowWithFeatures>(concat!(
        "SELECT ", meta_columns!(), ", features FROM cards WHERE status = 'ready'"
    ))
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| r.split())
    .collect();

    let cards: Vec<CatalogCard> = rows
        .into_iter()
        .filter_map(|(meta, features)| {
            let features: Features = serde_json::from_str(features.as_deref()?).ok()?;
            Some(CatalogCard { meta: meta_from_row(meta), features })
        })
        .collect();

    let count = cards.len();
    *state.catalog.write().unwrap() = cards;
    Ok(count)
}

// Adds or replaces one card in memory
fn put_in_index(state: &AppState, card: CatalogCard) {
    let mut cards = state.catalog.write().unwrap();
    match cards.iter_mut().find(|c| c.meta.sku.eq_ignore_ascii_case(&card.meta.sku)) {
        Some(existing) => *existing = card,
        None => cards.push(card),
    }
}

// Saves a fingerprint (or the reason it failed) for one card
async fn save_result(state: &AppState, meta: &CardMeta, result: Result<Features, String>) -> bool {
    match result {
        Ok(features) => {
            let json = serde_json::to_string(&features).unwrap();
            let saved = sqlx::query(
                "UPDATE cards SET status = 'ready', error = NULL, features = ? WHERE sku = ?",
            )
            .bind(&json)
            .bind(&meta.sku)
            .execute(&state.db)
            .await;
            if let Err(e) = saved {
                eprintln!("Couldn't save fingerprint for {}: {e}", meta.sku);
                return false;
            }
            put_in_index(state, CatalogCard { meta: meta.clone(), features });
            true
        }
        Err(reason) => {
            let reason: String = reason.chars().take(490).collect();
            let _ = sqlx::query("UPDATE cards SET status = 'failed', error = ?, features = NULL WHERE sku = ?")
                .bind(&reason)
                .bind(&meta.sku)
                .execute(&state.db)
                .await;
            state.catalog.write().unwrap().retain(|c| !c.meta.sku.eq_ignore_ascii_case(&meta.sku));
            false
        }
    }
}

// Works out the fingerprint off the main thread (it's heavy number crunching)
pub async fn fingerprint(bytes: Vec<u8>) -> Result<Features, String> {
    tokio::task::spawn_blocking(move || features::extract(&bytes))
        .await
        .map_err(|e| format!("Image processing stopped: {e}"))?
}

// ---------- Background import job ----------

// Downloads and fingerprints every card in "todo", a few at a time.
pub async fn run_import_job(state: AppState, todo: Vec<CardMeta>) {
    println!("Import started: {} card image(s) to process", todo.len());

    stream::iter(todo)
        .for_each_concurrent(DOWNLOADS_AT_ONCE, |meta| {
            let state = state.clone();
            async move {
                let result = match fetch::download_catalogue(&state.http, &meta.image_url).await {
                    Ok(bytes) => fingerprint(bytes).await,
                    Err(e) => Err(e),
                };
                if let Err(e) = &result {
                    eprintln!("Card {} failed: {e}", meta.sku);
                }
                let ok = save_result(&state, &meta, result).await;
                let mut status = state.import.lock().unwrap();
                status.done += 1;
                if !ok {
                    status.failed += 1;
                }
            }
        })
        .await;

    let mut status = state.import.lock().unwrap();
    status.running = false;
    status.finished_at = Some(now_secs());
    println!("Import finished: {} done, {} failed", status.done, status.failed);
}

// Starts the job unless one is already running. Returns false if busy.
fn start_job(state: &AppState, todo: Vec<CardMeta>) -> bool {
    {
        let mut status = state.import.lock().unwrap();
        if status.running {
            return false;
        }
        *status = ImportStatus {
            running: !todo.is_empty(),
            total: todo.len(),
            done: 0,
            failed: 0,
            started_at: Some(now_secs()),
            finished_at: if todo.is_empty() { Some(now_secs()) } else { None },
        };
    }
    if !todo.is_empty() {
        tokio::spawn(run_import_job(state.clone(), todo));
    }
    true
}

// At start-up: load the catalogue into memory, then finish any cards that were
// still waiting when the server stopped, and redo cards whose fingerprints were
// made with an older recipe. Returns how many cards are ready.
pub async fn startup(state: &AppState) -> Result<usize, ApiError> {
    let _ = sqlx::query(
        "UPDATE cards SET status = 'pending'
         WHERE status = 'ready' AND JSON_EXTRACT(features, '$.version') <> ?",
    )
    .bind(features::FEATURE_VERSION)
    .execute(&state.db)
    .await;

    let rows: Result<Vec<MetaRow>, _> =
        sqlx::query_as(concat!("SELECT ", meta_columns!(), " FROM cards WHERE status = 'pending'"))
            .fetch_all(&state.db)
            .await;
    let loaded = reload_index(state).await?;
    if let Ok(rows) = rows {
        if !rows.is_empty() {
            let todo = rows.into_iter().map(meta_from_row).collect();
            start_job(state, todo);
        }
    }
    Ok(loaded)
}

// ---------- Reading the SKU list (CSV or XLSX) ----------

struct ImportRow {
    line: usize,
    sku: String,
    image_url: String, // may be empty: then only the labels are updated
    name: Option<String>,
    size: Option<String>,
    color: Option<String>,
    design: Option<String>,
    height_cm: Option<f64>,
    width_cm: Option<f64>,
    weight_g: Option<f64>,
    gsm: Option<String>,
}

#[derive(Serialize)]
pub struct RowProblem {
    line: usize,
    sku: String,
    reason: String,
}

// "Image URL" -> "imageurl"
fn header_key(h: &str) -> String {
    h.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase()
}

fn find_column(headers: &[String], names: &[&str]) -> Option<usize> {
    headers.iter().position(|h| names.contains(&header_key(h).as_str()))
}

// Which optional columns the file has. A column that isn't in the file
// leaves the saved values alone (so a file with just sku + colour only changes colours).
#[derive(Clone, Copy)]
struct Columns {
    name: bool,
    size: bool,
    color: bool,
    design: bool,
    height: bool,
    width: bool,
    weight: bool,
    gsm: bool,
}

// "29.0cm" -> 29.0, "290 mm" -> 29.0, "11.5 in" -> 29.2. A bare number is taken as cm.
fn parse_cm(text: &str) -> Option<f64> {
    let lower = text.trim().to_lowercase();
    let number: String = lower.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    let value: f64 = number.parse().ok().filter(|v: &f64| *v > 0.0)?;
    Some(if lower.contains("mm") {
        value / 10.0
    } else if lower.contains("in") || lower.contains('"') {
        value * 2.54
    } else {
        value
    })
}

// "72.0g" -> 72.0, "0.5 kg" -> 500.0
fn parse_grams(text: &str) -> Option<f64> {
    let lower = text.trim().to_lowercase();
    let number: String = lower.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    let value: f64 = number.parse().ok().filter(|v: &f64| *v > 0.0)?;
    Some(if lower.contains("kg") { value * 1000.0 } else { value })
}

// "300, 270" -> "300,270"; anything without a number -> None
fn clean_gsm(text: &str) -> Option<String> {
    let parts: Vec<String> = text
        .split(|c: char| c == ',' || c == '/' || c == '&' || c.is_whitespace())
        .map(|p| p.chars().filter(|c| c.is_ascii_digit()).collect::<String>())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() { None } else { Some(parts.join(",")) }
}

fn rows_from_table(table: Vec<Vec<String>>) -> Result<(Vec<ImportRow>, Vec<RowProblem>, Columns), ApiError> {
    let mut iter = table.into_iter();
    let headers = iter.next().ok_or_else(|| ApiError::bad_request("The file is empty."))?;

    let sku_col = find_column(&headers, &["sku", "skucode", "skuid", "code", "productcode", "itemcode", "cardcode"]);
    let url_col = find_column(
        &headers,
        &["imageurl", "image", "imagelink", "url", "link", "img", "imgurl", "photo", "photourl", "picture"],
    );
    let (sku_col, url_col) = match (sku_col, url_col) {
        (Some(s), Some(u)) => (s, u),
        _ => {
            return Err(ApiError::bad_request(
                "The first row must have column names, including \"sku\" and \"image_url\". \
                 Optional columns: name, height, width, weight, gsm, size, colour, design.",
            ))
        }
    };
    let name_col = find_column(&headers, &["name", "title", "productname", "cardname"]);
    let size_col = find_column(&headers, &["size", "cardsize", "dimensions", "dimension"]);
    let color_col = find_column(&headers, &["color", "colour", "colors", "colours", "cardcolor", "cardcolour"]);
    let design_col = find_column(&headers, &["design", "category", "theme", "style", "designtype", "pattern", "motif"]);
    let height_col = find_column(&headers, &["height", "heightcm", "length", "lengthcm", "h"]);
    let width_col = find_column(&headers, &["width", "widthcm", "breadth", "w"]);
    let weight_col = find_column(&headers, &["weight", "weightg", "weightgrams", "wt"]);
    let gsm_col = find_column(&headers, &["gsm", "papergsm", "paperweight"]);
    let columns = Columns {
        name: name_col.is_some(),
        size: size_col.is_some(),
        color: color_col.is_some(),
        design: design_col.is_some(),
        height: height_col.is_some(),
        width: width_col.is_some(),
        weight: weight_col.is_some(),
        gsm: gsm_col.is_some(),
    };

    let cell = |row: &Vec<String>, col: Option<usize>| -> Option<String> {
        col.and_then(|c| row.get(c)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    };

    let mut rows = Vec::new();
    let mut problems = Vec::new();
    for (i, row) in iter.enumerate() {
        let line = i + 2; // +1 for the header, +1 because people count from 1
        if row.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        let sku = cell(&row, Some(sku_col)).unwrap_or_default();
        let image_url = cell(&row, Some(url_col)).unwrap_or_default();

        if sku.is_empty() {
            problems.push(RowProblem { line, sku, reason: "No SKU".into() });
            continue;
        }
        if sku.chars().count() > 100 {
            problems.push(RowProblem { line, sku, reason: "SKU is longer than 100 characters".into() });
            continue;
        }
        if !image_url.is_empty() && !(image_url.starts_with("http://") || image_url.starts_with("https://")) {
            problems.push(RowProblem { line, sku, reason: "Image link must start with http:// or https://".into() });
            continue;
        }
        rows.push(ImportRow {
            line,
            sku,
            image_url,
            name: cell(&row, name_col),
            size: cell(&row, size_col),
            color: cell(&row, color_col),
            design: cell(&row, design_col),
            height_cm: cell(&row, height_col).as_deref().and_then(parse_cm),
            width_cm: cell(&row, width_col).as_deref().and_then(parse_cm),
            weight_g: cell(&row, weight_col).as_deref().and_then(parse_grams),
            gsm: cell(&row, gsm_col).as_deref().and_then(clean_gsm),
        });
    }
    Ok((rows, problems, columns))
}

fn read_csv(bytes: &[u8]) -> Result<Vec<Vec<String>>, ApiError> {
    // Excel often saves CSVs with a "BOM" mark at the start: skip it
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true).from_reader(bytes);
    let mut table = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| ApiError::bad_request(format!("Couldn't read the CSV: {e}")))?;
        table.push(record.iter().map(|s| s.to_string()).collect());
    }
    Ok(table)
}

fn read_xlsx(bytes: Vec<u8>) -> Result<Vec<Vec<String>>, ApiError> {
    let mut book: Xlsx<_> = Xlsx::new(Cursor::new(bytes))
        .map_err(|e| ApiError::bad_request(format!("Couldn't open the Excel file: {e}")))?;
    let range = book
        .worksheet_range_at(0)
        .ok_or_else(|| ApiError::bad_request("The Excel file has no sheets."))?
        .map_err(|e| ApiError::bad_request(format!("Couldn't read the first sheet: {e}")))?;
    Ok(range.rows().map(|r| r.iter().map(|c| c.to_string()).collect()).collect())
}

// ---------- Routes ----------

#[derive(Serialize)]
pub struct ImportResponse {
    message: String,
    rows_read: usize,
    queued: usize,         // images to download and fingerprint
    unchanged: usize,      // same image link as before: kept, labels updated
    problems: Vec<RowProblem>,
}

// POST /catalog/import (login needed)
// Form field: one CSV or XLSX file. Add ?refresh=true to re-download every image.
pub async fn import(
    State(state): State<AppState>,
    _auth: AuthUser,
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
    mut multipart: Multipart,
) -> Result<Json<ImportResponse>, ApiError> {
    let refresh = params.get("refresh").is_some_and(|v| v == "true" || v == "1");

    if state.import.lock().unwrap().running {
        return Err(ApiError::conflict("An import is already running. Wait for it to finish, then try again."));
    }

    // Find the uploaded file
    let mut file: Option<(String, Vec<u8>)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Couldn't read the upload: {e}")))?
    {
        if let Some(name) = field.file_name().map(|n| n.to_string()) {
            let data = field.bytes().await.map_err(|e| ApiError::bad_request(e.to_string()))?;
            file = Some((name, data.to_vec()));
            break;
        }
    }
    let (file_name, bytes) = file.ok_or_else(|| ApiError::bad_request("Choose a CSV or XLSX file with your SKU list."))?;

    let ext = Path::new(&file_name).extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let table = match ext.as_str() {
        "csv" => read_csv(&bytes)?,
        "xlsx" => read_xlsx(bytes)?,
        _ => return Err(ApiError::bad_request("Use a CSV or XLSX file for the SKU list.")),
    };
    let (rows, mut problems, columns) = rows_from_table(table)?;
    let rows_read = rows.len() + problems.len();

    // A SKU listed twice: the last row wins
    let mut by_sku: Vec<ImportRow> = Vec::new();
    for row in rows {
        match by_sku.iter_mut().find(|r| r.sku.eq_ignore_ascii_case(&row.sku)) {
            Some(existing) => *existing = row,
            None => by_sku.push(row),
        }
    }

    // What's already saved, to skip images that haven't changed
    let existing: Vec<(String, String, String)> =
        sqlx::query_as("SELECT sku, image_url, status FROM cards").fetch_all(&state.db).await?;
    let existing: HashMap<String, (String, String)> = existing
        .into_iter()
        .map(|(sku, url, status)| (sku.to_lowercase(), (url, status)))
        .collect();

    let mut todo = Vec::new();
    let mut unchanged = 0;
    for row in by_sku {
        let before = existing.get(&row.sku.to_lowercase());
        let image_url = if row.image_url.is_empty() {
            match before {
                Some((url, _)) => url.clone(), // labels-only update
                None => {
                    problems.push(RowProblem { line: row.line, sku: row.sku, reason: "No image link".into() });
                    continue;
                }
            }
        } else {
            row.image_url.clone()
        };

        let needs_image = refresh
            || match before {
                Some((url, status)) => url != &image_url || status != "ready",
                None => true,
            };

        sqlx::query(
            "INSERT INTO cards (sku, name, image_url, size_label, color_label, design_label,
                                height_cm, width_cm, weight_g, gsm, status)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON DUPLICATE KEY UPDATE
               image_url = VALUES(image_url),
               name = IF(?, VALUES(name), name),
               size_label = IF(?, VALUES(size_label), size_label),
               color_label = IF(?, VALUES(color_label), color_label),
               design_label = IF(?, VALUES(design_label), design_label),
               height_cm = IF(?, VALUES(height_cm), height_cm),
               width_cm = IF(?, VALUES(width_cm), width_cm),
               weight_g = IF(?, VALUES(weight_g), weight_g),
               gsm = IF(?, VALUES(gsm), gsm),
               status = IF(?, 'pending', status)",
        )
        .bind(&row.sku)
        .bind(&row.name)
        .bind(&image_url)
        .bind(&row.size)
        .bind(&row.color)
        .bind(&row.design)
        .bind(row.height_cm)
        .bind(row.width_cm)
        .bind(row.weight_g)
        .bind(&row.gsm)
        .bind(if needs_image { "pending" } else { "ready" })
        .bind(columns.name)
        .bind(columns.size)
        .bind(columns.color)
        .bind(columns.design)
        .bind(columns.height)
        .bind(columns.width)
        .bind(columns.weight)
        .bind(columns.gsm)
        .bind(needs_image)
        .execute(&state.db)
        .await?;

        if needs_image {
            todo.push(load_meta(&state.db, &row.sku).await?);
        } else {
            unchanged += 1;
        }
    }

    // Pick up the new labels for cards that didn't need a new image
    reload_index(&state).await?;

    let queued = todo.len();
    if !start_job(&state, todo) {
        return Err(ApiError::conflict("An import is already running. Wait for it to finish, then try again."));
    }

    problems.sort_by_key(|p| p.line);
    Ok(Json(ImportResponse {
        message: if queued > 0 {
            format!("{queued} card image(s) are being downloaded and processed. This page updates as they finish.")
        } else {
            "Saved. No new images to process.".to_string()
        },
        rows_read,
        queued,
        unchanged,
        problems,
    }))
}

#[derive(Serialize)]
pub struct ImageResult {
    file: String,
    sku: String,
    ok: bool,
    error: Option<String>,
}

// POST /catalog/images (login needed)
// Card image files; each file name (without .jpg etc.) is the SKU.
pub async fn upload_images(
    State(state): State<AppState>,
    _auth: AuthUser,
    mut multipart: Multipart,
) -> Result<Json<Vec<ImageResult>>, ApiError> {
    tokio::fs::create_dir_all(CATALOG_IMAGE_DIR).await.map_err(ApiError::internal)?;
    let mut results = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(format!("Couldn't read the upload: {e}")))?
    {
        let Some(file) = field.file_name().map(|n| n.to_string()) else { continue };
        let path = Path::new(&file);
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let sku = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").trim().to_string();
        let data = field.bytes().await.map_err(|e| ApiError::bad_request(e.to_string()))?.to_vec();

        let fail = |sku: &str, reason: &str| ImageResult {
            file: file.clone(),
            sku: sku.to_string(),
            ok: false,
            error: Some(reason.to_string()),
        };

        if !["jpg", "jpeg", "png", "webp", "gif"].contains(&ext.as_str()) {
            results.push(fail(&sku, "Use JPG, PNG, WEBP or GIF images."));
            continue;
        }
        if sku.is_empty() || sku.chars().count() > 100 {
            results.push(fail(&sku, "Name the file after its SKU, like KC-1042.jpg."));
            continue;
        }

        let features = match fingerprint(data.clone()).await {
            Ok(f) => f,
            Err(e) => {
                results.push(fail(&sku, &e));
                continue;
            }
        };

        // Save the file as <safe sku>.<ext>, replacing any older image for this SKU
        let saved_as = format!("{}.{ext}", safe_name(&sku));
        tokio::fs::write(Path::new(CATALOG_IMAGE_DIR).join(&saved_as), &data)
            .await
            .map_err(ApiError::internal)?;
        let image_url = format!("{}/catalog-images/{saved_as}?v={}", state.public_url, now_secs());
        let json = serde_json::to_string(&features).unwrap();

        sqlx::query(
            "INSERT INTO cards (sku, image_url, status, features) VALUES (?, ?, 'ready', ?)
             ON DUPLICATE KEY UPDATE image_url = VALUES(image_url), status = 'ready',
               error = NULL, features = VALUES(features)",
        )
        .bind(&sku)
        .bind(&image_url)
        .bind(&json)
        .execute(&state.db)
        .await?;

        // Keep any labels and measurements this SKU already had from a list import
        let meta = load_meta(&state.db, &sku).await?;
        put_in_index(&state, CatalogCard { meta, features });
        results.push(ImageResult { file, sku, ok: true, error: None });
    }

    if results.is_empty() {
        return Err(ApiError::bad_request("No images received. Choose at least one card image."));
    }
    Ok(Json(results))
}

fn safe_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

#[derive(Serialize)]
pub struct StatusResponse {
    job: ImportStatus,
    total: i64,
    ready: i64,
    pending: i64,
    failed: i64,
}

// GET /catalog/status (login needed)
pub async fn status(State(state): State<AppState>, _auth: AuthUser) -> Result<Json<StatusResponse>, ApiError> {
    let (total, ready, pending, failed): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*),
                CAST(COALESCE(SUM(status = 'ready'), 0) AS SIGNED),
                CAST(COALESCE(SUM(status = 'pending'), 0) AS SIGNED),
                CAST(COALESCE(SUM(status = 'failed'), 0) AS SIGNED)
         FROM cards",
    )
    .fetch_one(&state.db)
    .await?;
    let job = state.import.lock().unwrap().clone();
    Ok(Json(StatusResponse { job, total, ready, pending, failed }))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct CardRow {
    sku: String,
    name: Option<String>,
    image_url: String,
    size_label: Option<String>,
    color_label: Option<String>,
    design_label: Option<String>,
    height_cm: Option<f64>,
    width_cm: Option<f64>,
    weight_g: Option<f64>,
    gsm: Option<String>,
    status: String,
    error: Option<String>,
    updated_at: String,
}

// GET /catalog/cards (login needed). Failed cards come first, so they're easy to fix.
pub async fn list_cards(State(state): State<AppState>, _auth: AuthUser) -> Result<Json<Vec<CardRow>>, ApiError> {
    let rows = sqlx::query_as(
        "SELECT sku, name, image_url, size_label, color_label, design_label,
                height_cm, width_cm, weight_g, gsm, status, error,
                DATE_FORMAT(updated_at, '%Y-%m-%d %H:%i:%s') AS updated_at
         FROM cards
         ORDER BY FIELD(status, 'failed', 'pending', 'ready'), sku",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

// DELETE /catalog/cards/{sku} (login needed)
pub async fn delete_card(
    State(state): State<AppState>,
    _auth: AuthUser,
    UrlPath(sku): UrlPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let result = sqlx::query("DELETE FROM cards WHERE sku = ?").bind(&sku).execute(&state.db).await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::not_found(format!("No card with SKU {sku}.")));
    }
    state.catalog.write().unwrap().retain(|c| !c.meta.sku.eq_ignore_ascii_case(&sku));
    Ok(Json(serde_json::json!({ "message": format!("Removed {sku}.") })))
}
