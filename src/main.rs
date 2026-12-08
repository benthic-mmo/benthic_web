mod auth;
mod db;
mod email;

use actix_session::{Session, SessionMiddleware, storage::CookieSessionStore};
use actix_web::{
    App, HttpResponse, HttpServer,
    cookie::Key,
    web::{self, Form, Path},
};
use confirm_email::{generate_token_with_expiration, validate_token};
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
use validator_rs::is_valid_email;

use crate::{
    auth::hash_password,
    db::{find_by_email, find_by_token},
    email::send_challenge_email,
};

fn default_smtp_port() -> u16 {
    587
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SmtpTls {
    Starttls,
    Tls,
    Plain,
}
impl Default for SmtpTls {
    fn default() -> Self {
        SmtpTls::Starttls
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub enum Permission {
    User,
    Admin,
    Moderator,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct UserSession {
    pub first_name: String,
    pub last_name: String,
    pub logged_in: bool,
    pub verified: bool,
    pub permissions: Permission,
}

#[derive(RustEmbed)]
#[folder = "site/_site/"]
struct JekyllAssets;

#[derive(Deserialize)]
struct LoginForm {
    first_name: String,
    last_name: String,
    password: String,
}

#[derive(Deserialize)]
struct SignupForm {
    first_name: String,
    last_name: String,
    email: String,
}

#[derive(Deserialize, Clone)]
struct EmailConfig {
    from_name: String,
    from_address: String,
    #[serde(default)]
    reply_to: Option<String>,
    #[serde(default)]
    subject_prefix: String,
    smtp: SmtpConfig,
}

#[derive(Deserialize, Clone)]
struct SmtpConfig {
    host: String,
    #[serde(default = "default_smtp_port")]
    port: u16,
    user: String,
    pass: String,
    tls: SmtpTls,
}

#[derive(Deserialize)]
struct SiteConfig {
    grid_name: String,
    base_url: String,
    #[serde(default)]
    admin_email: Option<String>,
    email: EmailConfig,
}

const SIDEBAR_GUEST: &str = include_str!("../site/_includes/navbars/guest.html");
const SIDEBAR_MARKER: &str = "<!-- NAVBAR_AUTH -->";

const HEADER_GUEST: &str = include_str!("../site/_includes/headers/guest.html");
const HEADER_MARKER: &str = "<!--HEADER_AUTH-->";

const CONFIG_YML: &str = include_str!("../config.yml");
const SESSION_KEY: &str = include_str!("../.session_key.txt");

fn inject_sidebar(html: &str) -> String {
    let Some(idx) = html.find(SIDEBAR_MARKER) else {
        return html.to_string();
    };
    let mut out = String::with_capacity(html.len() + 256);
    out.push_str(&html[..idx]);
    out.push_str(SIDEBAR_GUEST);
    out.push_str(&html[idx + SIDEBAR_MARKER.len()..]);
    out
}

fn inject_header(html: &str) -> String {
    let Some(idx) = html.find(HEADER_MARKER) else {
        return html.to_string();
    };
    let mut out = String::with_capacity(html.len() + 256);
    out.push_str(&html[..idx]);
    out.push_str(HEADER_GUEST);
    out.push_str(&html[idx + HEADER_MARKER.len()..]);
    out
}

async fn serve_index() -> HttpResponse {
    serve_file("index.html").await
}

async fn serve_page(path: Path<String>) -> HttpResponse {
    let mut target = path.into_inner();
    if target.is_empty() || target.ends_with('/') {
        target.push_str("index.html");
    } else if !target.contains('.') {
        target.push_str("/index.html");
    }
    serve_file(&target).await
}

async fn serve_file(target: &str) -> HttpResponse {
    let Some(file) = JekyllAssets::get(target) else {
        return HttpResponse::NotFound().finish();
    };

    if !target.ends_with(".html") {
        return HttpResponse::Ok()
            .content_type(content_type_for(target))
            .body(file.data.into_owned());
    }

    let html = String::from_utf8_lossy(&file.data);
    let rendered = inject_sidebar(&html);
    let rendered = inject_header(&rendered);

    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(rendered)
}

fn content_type_for(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") | None => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "application/javascript",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("woff2") => "font/woff2",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect("sqlite://session.db?mode=rwc")
        .await
        .expect("failed to open SQLite database");

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("failed to run migrations");

    let cfg: SiteConfig = serde_yaml::from_str(CONFIG_YML).expect("invalid config.yml");
    let site_config = web::Data::new(cfg);

    let secret_string = SESSION_KEY.trim().to_string();
    let session_key = Key::from(secret_string.as_bytes());
    let token_key = web::Data::new(secret_string);

    HttpServer::new(move || {
        App::new()
            .app_data(site_config.clone())
            .app_data(token_key.clone())
            .app_data(web::Data::new(pool.clone()))
            .wrap(
                SessionMiddleware::builder(CookieSessionStore::default(), session_key.clone())
                    .cookie_secure(false)
                    .cookie_http_only(true)
                    .build(),
            )
            .route("/login", web::post().to(login))
            .route("/signup", web::post().to(signup))
            .route("/confirm", web::get().to(confirm))
            .route("/set_password", web::post().to(set_password))
            .route("/", web::get().to(serve_index))
            .route("/{path:.*}", web::get().to(serve_page))
    })
    .bind(("127.0.0.1", 8080))?
    .run()
    .await
}

async fn login(form: Form<LoginForm>, session: Session) -> HttpResponse {
    if form.first_name.is_empty() || form.password.is_empty() {
        return redirect_with_error("/login", "missing_credentials");
    }

    let user = UserSession {
        first_name: form.first_name.clone(),
        last_name: form.last_name.clone(),
        logged_in: true,
        verified: false,
        permissions: Permission::User,
    };

    if session.insert("user", &user).is_err() {
        return redirect_with_error("/login", "session_error");
    }

    HttpResponse::SeeOther()
        .insert_header(("Location", "/"))
        .finish()
}

async fn signup(
    form: Form<SignupForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    if !is_valid_email(&form.email) {
        return redirect_with_error("/signup", "invalid_email_format");
    }
    if form.first_name.trim().is_empty() || form.last_name.trim().is_empty() {
        return redirect_with_error("/signup", "missing_credentials");
    }

    match find_by_email(&pool, &form.email).await {
        Ok(Some(existing)) if existing.verified => {
            log::info!("signup: duplicate verified email {}", form.email);
            return HttpResponse::SeeOther()
                .insert_header(("Location", "/signup?status=check_email"))
                .finish();
        }
        Ok(Some(_)) => {
            if let Err(e) = sqlx::query("DELETE FROM users WHERE email = ?")
                .bind(&form.email)
                .execute(pool.get_ref())
                .await
            {
                log::error!("signup: delete stale row failed: {e}");
                return redirect_with_error("/signup", "db_error");
            }
        }
        Ok(None) => {}
        Err(e) => {
            log::error!("signup: db lookup failed: {e}");
            return redirect_with_error("/signup", "db_error");
        }
    }

    let secret = token_key.get_ref().clone();
    let token = match generate_token_with_expiration(form.email.clone(), secret, 3600) {
        Ok(t) => t,
        Err(e) => {
            log::error!("signup: token generation failed: {e}");
            return redirect_with_error("/signup", "token_generation_failed");
        }
    };

    if let Err(e) = sqlx::query(
        r#"
        INSERT INTO users (first_name, last_name, email, password_hash, verification_token, verified)
        VALUES (?, ?, ?, NULL, ?, 0)
        "#,
    )
    .bind(&form.first_name)
    .bind(&form.last_name)
    .bind(&form.email)
    .bind(&token)
    .execute(pool.get_ref())
    .await
    {
        log::error!("signup: insert failed: {e}");
        return redirect_with_error("/signup", "db_error");
    }

    let confirmation_url = format!(
        "{}/confirm?token={}",
        cfg.base_url.trim_end_matches('/'),
        token
    );

    if let Err(e) =
        send_challenge_email(&cfg, &form.email, &form.first_name, &confirmation_url).await
    {
        log::error!("signup: email send failed: {e}");
        let _ = sqlx::query("DELETE FROM users WHERE email = ?")
            .bind(&form.email)
            .execute(pool.get_ref())
            .await;
        return redirect_with_error("/signup", "email_send_failed");
    }

    HttpResponse::SeeOther()
        .insert_header(("Location", "/signup?status=check_email"))
        .finish()
}

#[derive(Deserialize)]
struct ConfirmQuery {
    token: String,
}

async fn confirm(
    query: web::Query<ConfirmQuery>,
    pool: web::Data<SqlitePool>,
    token_key: web::Data<String>,
) -> HttpResponse {
    let secret = token_key.get_ref().clone();

    match validate_token(query.token.clone(), secret) {
        Ok(_email) => {
            let user = match find_by_token(&pool, &query.token).await {
                Ok(Some(u)) => u,
                Ok(None) => {
                    log::warn!("confirm: token valid but no row matches");
                    return redirect_with_error("/signup", "invalid_or_expired_token");
                }
                Err(e) => {
                    log::error!("confirm: db lookup failed: {e}");
                    return redirect_with_error("/signup", "db_error");
                }
            };

            if user.verified {
                return HttpResponse::SeeOther()
                    .insert_header(("Location", "/login"))
                    .finish();
            }

            HttpResponse::SeeOther()
                .insert_header(("Location", format!("/set_password?token={}", query.token)))
                .finish()
        }
        Err(e) => {
            log::warn!("confirm: token validation failed: {e}");
            redirect_with_error("/signup", "invalid_or_expired_token")
        }
    }
}

#[derive(Deserialize)]
struct SetPasswordForm {
    token: String,
    password: String,
    password_confirm: String,
}

async fn set_password(
    form: Form<SetPasswordForm>,
    session: Session,
    pool: web::Data<SqlitePool>,
    token_key: web::Data<String>,
) -> HttpResponse {
    if form.password.len() < 8 {
        return redirect_with_error(
            &format!("/set_password?token={}", form.token),
            "password_too_short",
        );
    }
    if form.password != form.password_confirm {
        return redirect_with_error(
            &format!("/set_password?token={}", form.token),
            "passwords_dont_match",
        );
    }

    let secret = token_key.get_ref().clone();
    if validate_token(form.token.clone(), secret).is_err() {
        return redirect_with_error("/signup", "invalid_or_expired_token");
    }

    let user = match find_by_token(&pool, &form.token).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return redirect_with_error("/signup", "invalid_or_expired_token");
        }
        Err(e) => {
            log::error!("set_password: lookup failed: {e}");
            return redirect_with_error("/signup", "db_error");
        }
    };

    if user.verified {
        return HttpResponse::SeeOther()
            .insert_header(("Location", "/login"))
            .finish();
    }

    let password_hash = match hash_password(&form.password) {
        Ok(h) => h,
        Err(e) => {
            log::error!("set_password: hashing failed: {e}");
            return redirect_with_error("/signup", "server_error");
        }
    };

    if let Err(e) = sqlx::query(
        r#"
        UPDATE users
        SET password_hash = ?,
            verified = 1,
            verified_at = datetime('now'),
            verification_token = NULL
        WHERE id = ?
        "#,
    )
    .bind(&password_hash)
    .bind(user.id)
    .execute(pool.get_ref())
    .await
    {
        log::error!("set_password: update failed: {e}");
        return redirect_with_error("/signup", "db_error");
    }

    let session_user = UserSession {
        first_name: user.first_name,
        last_name: user.last_name,
        logged_in: true,
        verified: true,
        permissions: Permission::User,
    };
    if session.insert("user", &session_user).is_err() {
        return redirect_with_error("/login", "session_error");
    }

    HttpResponse::SeeOther()
        .insert_header(("Location", "/"))
        .finish()
}

fn redirect_with_error(path: &str, code: &str) -> HttpResponse {
    HttpResponse::SeeOther()
        .insert_header(("Location", format!("{}?error={}", path, code)))
        .finish()
}
