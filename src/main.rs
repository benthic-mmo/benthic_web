mod db;
mod grid;
mod grid_status;
mod notices;
mod plugins;
mod routes;
mod sim_management;

use actix_governor::{Governor, GovernorConfigBuilder};
use actix_session::{Session, SessionMiddleware, storage::CookieSessionStore};
use actix_web::{
    App, Error, HttpResponse, HttpServer,
    body::{BoxBody, MessageBody},
    cookie::Key,
    dev::{ServiceRequest, ServiceResponse},
    middleware::{Next, from_fn},
    web::{self, Path},
};
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqlitePoolOptions;

use crate::{
    grid_status::GridStatus,
    sim_management::{
        plugins::plugin_manager,
        start_sim::{initialize_ini, initialize_opensim},
    },
};

fn default_smtp_port() -> u16 {
    587
}

use std::{borrow::Cow, path::PathBuf};

#[derive(Debug, Clone)]
pub(crate) enum RedirectTarget {
    Home,
    Account,
    AccountEmail,
    AccountPassword,
    AccountDelete,
    Login,
    Signup,
    Confirm,
    ModerationUsers,
    HypergridBans,
    ModerationEmails,

    /// Dynamic target: a fixed path plus one query param, e.g. `/set_password?token=…`.
    Dynamic {
        path: &'static str,
        param: Option<(&'static str, String)>,
    },
}

impl RedirectTarget {
    /// Construct a dynamic target: `path` with an optional `key=value` query.
    pub(crate) fn dynamic(path: &'static str, param: Option<(&'static str, &str)>) -> Self {
        Self::Dynamic {
            path,
            param: param.map(|(k, v)| (k, v.to_string())),
        }
    }

    pub(crate) fn path(&self) -> Cow<'static, str> {
        match self {
            Self::Home => Cow::Borrowed("/"),
            Self::Account => Cow::Borrowed("/account"),
            Self::AccountEmail => Cow::Borrowed("/account/email"),
            Self::AccountPassword => Cow::Borrowed("/account/password"),
            Self::AccountDelete => Cow::Borrowed("/account/delete"),
            Self::Login => Cow::Borrowed("/login"),
            Self::Signup => Cow::Borrowed("/signup"),
            Self::Confirm => Cow::Borrowed("/confirm"),
            Self::ModerationUsers => Cow::Borrowed("/moderation/users"),
            Self::HypergridBans => Cow::Borrowed("/plugins/bans/hypergrid"),
            Self::ModerationEmails => Cow::Borrowed("/moderation/email"),
            Self::Dynamic {
                path,
                param: Some((k, v)),
            } => Cow::Owned(format!("{path}?{k}={v}")),
            Self::Dynamic { path, param: None } => Cow::Borrowed(path),
        }
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum SmtpTls {
    #[default]
    Starttls,
    Tls,
    Plain,
}

#[derive(Debug, Deserialize, Clone)]
pub struct EmailConfig {
    pub from_name: String,
    pub from_address: String,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub subject_prefix: String,
    pub smtp: SmtpConfig,
}

#[derive(Debug, Deserialize, Clone)]
pub struct SmtpConfig {
    pub host: String,
    #[serde(default = "default_smtp_port")]
    pub port: u16,
    pub user: String,
    pub pass: String,
    pub tls: SmtpTls,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SignupStatus {
    Open,
    Closed,
    Request,
}

#[derive(Debug, Deserialize)]
pub struct SiteConfig {
    pub grid_name: String,
    pub base_url: String,
    pub grid_url: String,
    pub opensim_bin_path: PathBuf,
    pub opensim_database_path: PathBuf,
    #[serde(default)]
    pub admin_email: Option<String>,
    pub email: EmailConfig,
    pub logo_email: String,
    pub signups_allowed: SignupStatus,
    pub plugins: Plugins,
    pub enable_ini_editing: bool,
    pub plugins_repo: String,
    pub manage_sim: bool,
    pub db: SimDatabase,
}

#[derive(Debug, Deserialize)]
pub struct SimDatabase {
    url: String,
    port: i32,
    username: String,
    password: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Plugins {
    bans: Bans,
    reports: Reports,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Bans {
    enabled: bool,
    db_path: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Reports {
    enabled: bool,
    db_path: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Admin = 0,
    Moderator = 5,
    User = 99,
}

impl Permission {
    pub fn from_db(role: i64) -> Self {
        match role {
            r if r <= Permission::Admin as i64 => Permission::Admin,
            r if r <= Permission::Moderator as i64 => Permission::Moderator,
            _ => Permission::User,
        }
    }

    pub fn at_least(self, min: Permission) -> bool {
        (self as i64) <= (min as i64)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct UserSession {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub logged_in: bool,
    pub verified: bool,
    pub permissions: Permission,
}

#[derive(RustEmbed)]
#[folder = "site/_site/"]
pub(crate) struct JekyllAssets;

const SIDEBAR_GUEST: &str = include_str!("../site/_includes/navbars/guest.html");
const SIDEBAR_USER: &str = include_str!("../site/_includes/navbars/user.html");
const SIDEBAR_MARKER: &str = "<!-- NAVBAR_AUTH -->";

const HEADER_GUEST: &str = include_str!("../site/_includes/headers/guest.html");
const HEADER_USER: &str = include_str!("../site/_includes/headers/user.html");
const HEADER_MARKER: &str = "<!--HEADER_AUTH-->";

const CONFIG_YML: &str = include_str!("../config.yml");
const SESSION_KEY: &str = include_str!("../.session_key.txt");

pub(crate) fn current_user(session: &Session) -> Option<UserSession> {
    session
        .get::<UserSession>("user")
        .ok()
        .flatten()
        .filter(|u| u.logged_in && u.verified)
}

fn strip_between(html: &str, start: &str, end: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find(start) {
        out.push_str(&rest[..i]);
        let after = &rest[i + start.len()..];
        match after.find(end) {
            Some(j) => rest = &after[j + end.len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn render_sidebar(viewer: Option<&UserSession>, config: web::Data<SiteConfig>) -> String {
    let mut s = SIDEBAR_USER.to_string();
    let is_mod_or_above = viewer
        .map(|u| u.permissions.at_least(Permission::Moderator))
        .unwrap_or(false);
    if is_mod_or_above {
        s = s
            .replace("<!-- MODERATOR_START -->", "")
            .replace("<!-- MODERATOR_END -->", "");
    } else {
        s = strip_between(&s, "<!-- MODERATOR_START -->", "<!-- MODERATOR_END -->");
    }
    let is_admin = viewer
        .map(|u| u.permissions.at_least(Permission::Admin))
        .unwrap_or(false);
    if is_admin {
        s = s
            .replace("<!-- ADMIN_START -->", "")
            .replace("<!-- ADMIN_END -->", "");
    } else {
        s = strip_between(&s, "<!-- ADMIN_START -->", "<!-- ADMIN_END -->");
    }
    if config.plugins.bans.enabled {
        s = s
            .replace("<!-- PLUGIN_BANS_START -->", "")
            .replace("<!-- PLUGIN_BANS_END -->", "")
    } else {
        s = strip_between(&s, "<!-- PLUGIN_BANS_START -->", "<!-- PLUGIN_BANS_END -->")
    }
    if config.plugins.reports.enabled {
        s = s
            .replace("<!-- PLUGIN_REPORTS_START -->", "")
            .replace("<!-- PLUGIN_REPORTS_END -->", "")
    } else {
        s = strip_between(
            &s,
            "<!-- PLUGIN_REPORTS_START -->",
            "<!-- PLUGIN_REPORTS_END -->",
        )
    }
    if let Some(u) = viewer {
        s = s
            .replace("__FIRST_NAME__", &u.first_name)
            .replace("__LAST_NAME__", &u.last_name);
    }
    s
}

fn render_header(viewer: Option<&UserSession>) -> String {
    let mut s = HEADER_USER.to_string();
    let is_mod_or_above = viewer
        .map(|u| u.permissions.at_least(Permission::Moderator))
        .unwrap_or(false);
    if is_mod_or_above {
        s = s
            .replace("<!-- MODERATOR_START -->", "")
            .replace("<!-- MODERATOR_END -->", "");
    } else {
        s = strip_between(&s, "<!-- MODERATOR_START -->", "<!-- MODERATOR_END -->");
    }
    let is_admin = viewer
        .map(|u| u.permissions.at_least(Permission::Admin))
        .unwrap_or(false);
    if is_admin {
        s = s
            .replace("<!-- ADMIN_START -->", "")
            .replace("<!-- ADMIN_END -->", "");
    } else {
        s = strip_between(&s, "<!-- ADMIN_START -->", "<!-- ADMIN_END -->");
    }
    if let Some(u) = viewer {
        s = s
            .replace("__FIRST_NAME__", &u.first_name)
            .replace("__LAST_NAME__", &u.last_name);
    }
    s
}

fn inject_sidebar(
    html: &str,
    viewer: Option<&UserSession>,
    config: web::Data<SiteConfig>,
) -> String {
    let Some(idx) = html.find(SIDEBAR_MARKER) else {
        return html.to_string();
    };
    let fragment = match viewer {
        Some(_) => render_sidebar(viewer, config),
        None => SIDEBAR_GUEST.to_string(),
    };
    let mut out = String::with_capacity(html.len() + fragment.len());
    out.push_str(&html[..idx]);
    out.push_str(&fragment);
    out.push_str(&html[idx + SIDEBAR_MARKER.len()..]);
    out
}

fn inject_header(html: &str, viewer: Option<&UserSession>) -> String {
    let Some(idx) = html.find(HEADER_MARKER) else {
        return html.to_string();
    };
    let fragment = match viewer {
        Some(_) => render_header(viewer),
        None => HEADER_GUEST.to_string(),
    };
    let mut out = String::with_capacity(html.len() + fragment.len());
    out.push_str(&html[..idx]);
    out.push_str(&fragment);
    out.push_str(&html[idx + HEADER_MARKER.len()..]);
    out
}

pub(crate) fn render_page(
    content: &str,
    viewer: Option<&UserSession>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let html = inject_sidebar(content, viewer, config);
    let html = inject_header(&html, viewer);
    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(html)
}

fn under(path: &str, prefix: &str) -> bool {
    let first = path.split('/').next().unwrap_or("");
    first.eq_ignore_ascii_case(prefix)
}

async fn serve_index(session: Session, config: web::Data<SiteConfig>) -> HttpResponse {
    serve_file("index.html", &session, config).await
}

async fn serve_page(
    path: Path<String>,
    session: Session,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let mut target = path.into_inner();
    if target.is_empty() || target.ends_with('/') {
        target.push_str("index.html");
    } else if !target.contains('.') {
        target.push_str("/index.html");
    }
    serve_file(&target, &session, config).await
}

async fn serve_file(
    target: &str,
    session: &Session,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let viewer = current_user(session);

    if under(target, "admin") {
        let ok = viewer
            .as_ref()
            .map(|u| u.permissions.at_least(Permission::Admin))
            .unwrap_or(false);
        if !ok {
            return HttpResponse::Forbidden().finish();
        }
    }
    if under(target, "moderation") {
        let ok = viewer
            .as_ref()
            .map(|u| u.permissions.at_least(Permission::Moderator))
            .unwrap_or(false);
        if !ok {
            return HttpResponse::Forbidden().finish();
        }
    }
    if under(target, "bans") {
        let ok = viewer
            .as_ref()
            .map(|u| u.permissions.at_least(Permission::Moderator))
            .unwrap_or(false);
        if !ok {
            return HttpResponse::Forbidden().finish();
        }
    }

    let Some(file) = JekyllAssets::get(target) else {
        return HttpResponse::NotFound().finish();
    };

    if !target.ends_with(".html") {
        return HttpResponse::Ok()
            .content_type(content_type_for(target))
            .body(file.data.into_owned());
    }

    let html = String::from_utf8_lossy(&file.data);
    render_page(&html, viewer.as_ref(), config)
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
    use std::time::Duration;

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let db_path = concat!(env!("CARGO_MANIFEST_DIR"), "/.session.db");

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect(&format!("sqlite://{db_path}?mode=rwc"))
        .await
        .expect("failed to open SQLite database");

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("failed to run migrations");

    let cfg: SiteConfig = serde_yaml::from_str(CONFIG_YML).expect("invalid config.yml");

    if cfg.manage_sim
        && cfg.enable_ini_editing
        && let Err(e) = initialize_ini(&cfg.opensim_bin_path, &cfg.grid_url)
    {
        log::error!("OpenSim and Robust failed to launch: {e}")
    };

    if cfg.enable_ini_editing
        && let Err(e) = plugin_manager(
            cfg.plugins.clone(),
            cfg.opensim_bin_path.clone(),
            cfg.plugins_repo.clone(),
        )
    {
        log::error!("OpenSim plugin initialization failed: {e:#}");
        std::process::exit(1);
    }
    if cfg.manage_sim
        && let Err(e) = initialize_opensim(
            &cfg.opensim_bin_path.clone(),
            &cfg.opensim_database_path.clone(),
            Some(&cfg.db),
        )
    {
        log::error!("OpenSim process initialization failed: {e:#}");
        std::process::exit(1);
    }

    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("failed to build HTTP client");

    let grid_url = cfg.grid_url.clone();

    let initially_available = check_grid_reachable(&http_client, &grid_url).await.is_ok();

    let grid_status = GridStatus::new(initially_available);

    if initially_available {
        log::info!("ROBUST reachable at {}", grid_url);
    } else {
        log::warn!(
            "ROBUST unavailable at {}. Website entering maintenance mode.",
            grid_url
        );
    }

    {
        let client = http_client.clone();
        let url = grid_url.clone();
        let status = grid_status.clone();

        actix_web::rt::spawn(async move {
            let mut interval = actix_web::rt::time::interval(Duration::from_secs(10));

            loop {
                interval.tick().await;

                let available = check_grid_reachable(&client, &url).await.is_ok();

                let previous = status.is_available();

                if available != previous {
                    if available {
                        log::info!("OpenSim is reachable again. Website restored.");
                    } else {
                        log::warn!(
                            "OpenSim became unreachable. Website entering maintenance mode."
                        );
                    }
                }

                status.set_available(available);
            }
        });
    }

    let site_config = web::Data::new(cfg);

    let secret_string = SESSION_KEY.trim().to_string();
    let session_key = Key::from(secret_string.as_bytes());
    let token_key = web::Data::new(secret_string);

    let governor_conf = GovernorConfigBuilder::default()
        .seconds_per_request(2)
        .burst_size(20)
        .use_headers()
        .finish()
        .expect("invalid governor config");

    HttpServer::new(move || {
        let mut app = App::new()
            .app_data(site_config.clone())
            .app_data(token_key.clone())
            .app_data(web::Data::new(pool.clone()))
            .app_data(web::Data::new(http_client.clone()))
            .app_data(web::Data::new(grid_url.clone()))
            .app_data(web::Data::new(grid_status.clone()))
            .wrap(Governor::new(&governor_conf))
            // prevents requests when the grid is not up
            .wrap(from_fn(grid_guard))
            .wrap(
                SessionMiddleware::builder(CookieSessionStore::default(), session_key.clone())
                    .cookie_secure(false)
                    .cookie_http_only(true)
                    .build(),
            )
            .configure(routes::password::configure)
            .configure(routes::registration::configure)
            .configure(routes::account::configure)
            .configure(routes::login::configure)
            .configure(routes::moderation::configure);
        if site_config.plugins.bans.enabled {
            let db_path = site_config
                .opensim_bin_path
                .join(&site_config.plugins.bans.db_path);
            app = app.configure(plugins::bans::configure(db_path));
        }
        if site_config.plugins.reports.enabled {
            let db_path = site_config
                .opensim_bin_path
                .join(&site_config.plugins.reports.db_path);
            app = app.configure(plugins::reports::configure(db_path));
        }

        app.route("/health", web::get().to(health))
            .route("/", web::get().to(serve_index))
            .route("/{path:.*}", web::get().to(serve_page))
    })
    .bind(("127.0.0.1", 8080))?
    .run()
    .await
}

async fn check_grid_reachable(client: &reqwest::Client, grid_url: &str) -> Result<(), String> {
    let url = format!("{}/accounts", grid_url.trim_end_matches('/'));

    client
        .get(&url)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .map(|_| ())
        .map_err(|e| format!("ROBUST at {} is unreachable: {}", grid_url, e))
}

async fn health(
    client: web::Data<reqwest::Client>,
    grid_url: web::Data<String>,
) -> actix_web::HttpResponse {
    let url = format!("{}/accounts", grid_url.as_str());
    match client.get(&url).send().await {
        Ok(_) => actix_web::HttpResponse::Ok().body("ok"),
        Err(e) => {
            log::error!("health: ROBUST unreachable: {e}");
            actix_web::HttpResponse::ServiceUnavailable().body("grid unreachable")
        }
    }
}

async fn grid_guard(
    req: ServiceRequest,
    next: Next<impl MessageBody + 'static>,
) -> Result<ServiceResponse<BoxBody>, Error> {
    use actix_web::http::header;

    let available = req
        .app_data::<web::Data<GridStatus>>()
        .map(|s| s.is_available())
        .unwrap_or(false);

    let allowed = matches!(
        req.path(),
        "/health" | "/grid_unavailable" | "/grid_unavailable/"
    );

    if !available && !allowed {
        let response = HttpResponse::SeeOther()
            .insert_header((header::LOCATION, "/grid_unavailable"))
            .finish();
        return Ok(req.into_response(response));
    }

    let res = next.call(req).await?;
    Ok(res.map_into_boxed_body())
}
