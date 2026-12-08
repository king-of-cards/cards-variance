// Card Variance backend
// Routes:
//   GET  /            -> hello message (no login needed)
//   POST /register    -> create an account, returns a login token
//   POST /login       -> log in, returns a login token
//   GET  /dashboard   -> the logged-in user's details and uploads (login needed)
//   POST /upload      -> upload card files (login needed)
//
// Card catalogue (login needed) - see catalog.rs
//   POST   /catalog/import       -> SKU list (CSV/XLSX: sku, image_url, ...)
//   POST   /catalog/images       -> card image files named after their SKU
//   GET    /catalog/status       -> import progress and counts
//   GET    /catalog/cards        -> every card and its status
//   DELETE /catalog/cards/{sku}  -> remove a card
//   GET    /catalog-images/...   -> images uploaded with /catalog/images
//
// Related cards (public, for customers) - see related.rs
//   GET  /related?sku=...  -> related cards by colour, size, design and image
//   POST /related/image    -> same, from a photo of a card
//   POST /related/link     -> same, from a link to a card image
//   GET  /skus?q=...       -> SKU suggestions while typing

mod auth;
mod catalog;
mod error;
mod features;
mod fetch;
mod related;
mod upload;

use axum::{
    extract::DefaultBodyLimit,
    http::{
        header::{AUTHORIZATION, CONTENT_TYPE},
        HeaderValue, Method,
    },
    routing::{delete, get, post},
    Router,
};
use std::sync::{Arc, Mutex, RwLock};
use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions, MySqlSslMode};
use tower_http::{cors::CorsLayer, services::ServeDir};

// Things every request handler can use: the database and the secret for login tokens.
// #[derive(Clone)] is needed because Axum gives each request its own copy.
#[derive(Clone)]
pub struct AppState {
    pub db: MySqlPool,
    pub jwt_secret: String,
    pub jwt_expiry_hours: u64,
    // Every ready card and its fingerprint, kept in memory for fast searches
    pub catalog: Arc<RwLock<Vec<catalog::CatalogCard>>>,
    // Progress of the current SKU-list import
    pub import: Arc<Mutex<catalog::ImportStatus>>,
    // For downloading catalogue images
    pub http: reqwest::Client,
    // This backend's own address, used in links to uploaded card images
    pub public_url: String,
}

#[tokio::main]
async fn main() {
    // Read settings from the .env file
    dotenvy::dotenv().ok();
    let jwt_secret = required_env("JWT_SECRET");
    let jwt_expiry_hours: u64 = std::env::var("JWT_EXPIRY_HOURS")
        .unwrap_or_else(|_| "24".to_string())
        .parse()
        .expect("JWT_EXPIRY_HOURS must be a whole number, like 24");
    let port = std::env::var("PORT").unwrap_or_else(|_| "8080".to_string());

    // Connect to MySQL (AWS RDS)
    let db = connect_mysql().await;
    create_tables(&db).await;
    catalog::create_table(&db).await;

    let public_url = std::env::var("PUBLIC_URL")
        .unwrap_or_else(|_| format!("http://localhost:{port}"))
        .trim_end_matches('/')
        .to_string();

    let state = AppState {
        db,
        jwt_secret,
        jwt_expiry_hours,
        catalog: Arc::new(RwLock::new(Vec::new())),
        import: Arc::new(Mutex::new(catalog::ImportStatus::default())),
        http: fetch::catalogue_client(),
        public_url,
    };

    // Load the card catalogue into memory, and finish any import that was
    // interrupted when the server last stopped
    let loaded = catalog::startup(&state)
        .await
        .unwrap_or_else(|_| panic!("Couldn't load the card catalogue"));
    println!("Card catalogue loaded: {loaded} card(s) ready");

    // CORS: which websites may call this backend. Set ALLOWED_ORIGINS in .env
    // (comma-separated) when the frontend is on a real domain.
    // Authorization must be listed by name: browsers don't count it under "*".
    let origins: Vec<HeaderValue> = std::env::var("ALLOWED_ORIGINS")
        .unwrap_or_else(|_| "http://localhost:5173".to_string())
        .split(',')
        .filter_map(|o| o.trim().parse().ok())
        .collect();
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([Method::GET, Method::POST, Method::DELETE])
        .allow_headers([AUTHORIZATION, CONTENT_TYPE]);

    let app = Router::new()
        .route("/", get(hello))
        .route("/register", post(auth::register))
        .route("/login", post(auth::login))
        .route("/dashboard", get(auth::dashboard))
        .route("/upload", post(upload::upload))
        .route("/catalog/import", post(catalog::import))
        .route("/catalog/images", post(catalog::upload_images))
        .route("/catalog/status", get(catalog::status))
        .route("/catalog/cards", get(catalog::list_cards))
        .route("/catalog/cards/{sku}", delete(catalog::delete_card))
        .nest_service("/catalog-images", ServeDir::new(catalog::CATALOG_IMAGE_DIR))
        .route("/related", get(related::by_sku))
        .route("/related/image", post(related::by_image))
        .route("/related/link", post(related::by_link))
        .route("/skus", get(related::suggest))
        .layer(DefaultBodyLimit::max(upload::MAX_UPLOAD_BYTES))
        .layer(cors)
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}"))
        .await
        .unwrap();

    println!("Server running on http://localhost:{port}");
    axum::serve(listener, app).await.unwrap();
}

async fn hello() -> &'static str {
    "Hello, world! from the Card Variance backend"
}

// Reads a setting from .env and stops with a clear message if it's missing
fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is missing. Add it to the .env file."))
}

// Builds the MySQL connection from the MYSQL_* settings in .env
async fn connect_mysql() -> MySqlPool {
    let host = required_env("MYSQL_HOST");
    let port: u16 = std::env::var("MYSQL_PORT")
        .unwrap_or_else(|_| "3306".to_string())
        .parse()
        .expect("MYSQL_PORT must be a number, like 3306");
    let user = required_env("MYSQL_USER");
    let password = required_env("MYSQL_PASSWORD");
    let database = required_env("MYSQL_DB");

    // Encryption between this app and RDS:
    //   preferred   = encrypt if the server supports it (default)
    //   true        = must encrypt
    //   skip-verify = must encrypt (same as true here: RDS's certificate is
    //                 issued by Amazon's own authority, which isn't checked)
    //   false       = don't encrypt
    let tls = std::env::var("MYSQL_TLS").unwrap_or_else(|_| "preferred".to_string());
    let ssl_mode = match tls.trim().to_lowercase().as_str() {
        "true" | "skip-verify" => MySqlSslMode::Required,
        "false" => MySqlSslMode::Disabled,
        _ => MySqlSslMode::Preferred,
    };

    let options = MySqlConnectOptions::new()
        .host(&host)
        .port(port)
        .username(&user)
        .password(&password)
        .database(&database)
        .ssl_mode(ssl_mode);

    // A "pool" keeps a few connections open and reuses them, which is faster
    // than connecting to RDS again for every request.
    let pool = MySqlPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .unwrap_or_else(|e| panic!("Couldn't connect to MySQL at {host}:{port} (database {database}): {e}"));

    println!("Connected to MySQL database {database} on {host}");
    pool
}

// Creates the tables the first time the server starts.
// "IF NOT EXISTS" means it's safe to run on every start.
async fn create_tables(db: &MySqlPool) {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS users (
            id            BIGINT AUTO_INCREMENT PRIMARY KEY,
            name          VARCHAR(255) NOT NULL,
            email         VARCHAR(255) NOT NULL UNIQUE,
            password_hash VARCHAR(255) NOT NULL,
            created_at    DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(db)
    .await
    .expect("Couldn't create the users table");

    sqlx::query(
        "CREATE TABLE IF NOT EXISTS uploads (
            id            BIGINT AUTO_INCREMENT PRIMARY KEY,
            user_id       BIGINT NOT NULL,
            original_name VARCHAR(255) NOT NULL,
            saved_as      VARCHAR(255) NOT NULL,
            size_bytes    BIGINT NOT NULL,
            uploaded_at   DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (user_id) REFERENCES users(id)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
    )
    .execute(db)
    .await
    .expect("Couldn't create the uploads table");
}