mod grid;
mod main_templates;
mod notices;
mod plugins;
mod routes;
mod sim_management;

use crate::{
    grid::{
        generate_accounts::import_opensim_users,
        health::{GridStatus, check_grid_reachable, health, start_grid_monitor},
    },
    main_templates::{current_user, render_page},
    routes::administration::AdminState,
    sim_management::{
        plugins::plugin_manager,
        start_sim::{initialize_ini, initialize_opensim},
    },
};
use actix_governor::{
    Governor, GovernorConfigBuilder, KeyExtractor, PeerIpKeyExtractor, SimpleKeyExtractionError,
    governor::{NotUntil, clock::QuantaInstant},
};
use actix_session::{Session, SessionMiddleware, storage::CookieSessionStore};
use actix_web::{
    App, HttpResponse, HttpResponseBuilder, HttpServer,
    cookie::Key,
    dev::ServiceRequest,
    http::StatusCode,
    web::{self, Path},
};
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqlitePoolOptions;
use std::{
    borrow::Cow,
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Debug, Clone)]
pub(crate) enum RedirectTarget {
    Home,
    Account,
    AccountEmail,
    AccountPassword,
    AccountDelete,

    Login,
    Signup,
    ModerationUsers,
    HypergridBans,
    ModerationEmails,
    ForgotPassword,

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
            Self::ModerationUsers => Cow::Borrowed("/moderation/users"),
            Self::HypergridBans => Cow::Borrowed("/plugins/bans/hypergrid"),
            Self::ModerationEmails => Cow::Borrowed("/moderation/email"),
            Self::ForgotPassword => Cow::Borrowed("/forgot_password"),
            Self::Dynamic {
                path,
                param: Some((k, v)),
            } => Cow::Owned(format!("{path}?{k}={v}")),
            Self::Dynamic { path, param: None } => Cow::Borrowed(path),
        }
    }
}
/// smtp tls options
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum SmtpTls {
    #[default]
    Starttls,
    Tls,
    Plain,
}

/// Status of the simulator signups
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SignupStatus {
    Open,
    Closed,
    Request,
}

/// User permissions enum.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Owner of the server
    Admin = 0,
    /// can moderate users and respond to reports
    Moderator = 5,
    /// general user permission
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

/// struct for config.yml
#[derive(Debug, Deserialize)]
pub struct SiteConfig {
    pub grid_name: String,
    pub admin_email: String,

    pub base_url: String,
    pub grid: GridConfig,

    pub signups_allowed: SignupStatus,

    pub email: EmailConfig,

    pub manage_sim: bool,
    pub enable_ini_editing: bool,
    pub opensim: Option<OpensimPaths>,
    pub db: Option<SimDatabase>,
    pub console: Option<ConsoleConfig>,
    pub plugins: Option<Plugins>,
    pub logo_email: String,
    pub import_users: bool,
}
impl SiteConfig {
    /// validate that the config is properly written.
    /// ensures certain values have other values set, and modifies the plugins db to the running
    /// opensim dir.
    pub fn resolve_and_validate(&mut self) -> anyhow::Result<()> {
        let needs_opensim = self.manage_sim
            || self.enable_ini_editing
            || self.plugins.as_ref().is_some_and(Plugins::any_enabled);

        let Some(opensim) = self.opensim.as_mut() else {
            if needs_opensim {
                anyhow::bail!(
                    "`opensim` section is required when manage_sim, \
                     enable_ini_editing, or any plugin is enabled"
                );
            }
            return Ok(());
        };

        if needs_opensim && !opensim.bin_path.is_dir() {
            anyhow::bail!(
                "opensim.bin_path does not exist: {} \
                 (required by manage_sim / enable_ini_editing / plugins)",
                opensim.bin_path.display()
            );
        }

        let bin = opensim.bin_path.clone();

        if let Some(db) = opensim.database_path.as_mut()
            && db.is_relative()
        {
            *db = bin.join(&*db);
        }

        if let Some(plugins) = self.plugins.as_mut() {
            for (name, db) in [
                ("bans", &mut plugins.bans.db_path),
                ("reports", &mut plugins.reports.db_path),
            ] {
                if db.as_os_str().is_empty() {
                    anyhow::bail!("plugins.{name}.db_path must not be empty");
                }
                if db.is_relative() {
                    *db = bin.join(&*db);
                }
            }
        }

        if self.manage_sim && opensim.database_path.is_none() {
            anyhow::bail!("opensim.database_path is required when manage_sim is true");
        }

        if let Some(plugins) = &self.plugins
            && plugins.any_enabled()
            && plugins.plugins_repo.trim().is_empty()
        {
            anyhow::bail!("plugins.plugins_repo is required when any plugin is enabled");
        }

        Ok(())
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct GridConfig {
    pub grid_url: String,
    pub grid_port: i64,
    pub internal_port: i64,
    pub http_port: i64,
    pub udp_port: i64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ConsoleConfig {
    pub user: String,
    pub pass: String,
    pub url: String,
    pub robust_port: i64,
    pub opensim_port: i64,
}

/// SMTP config from config.yaml
/// sets up the mail server for sending emails from the server
#[derive(Debug, Deserialize, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
    pub tls: SmtpTls,
}

/// Config for contents of emails sent by the server
#[derive(Debug, Deserialize, Clone)]
pub struct EmailConfig {
    pub from_name: String,
    pub from_address: String,
    pub reply_to: String,
    pub subject_prefix: String,
    pub smtp: SmtpConfig,
}

/// Database data for the server
#[derive(Debug, Deserialize, Clone)]
pub struct SimDatabase {
    pub url: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

/// Paths for the opensim bin and the database if the server is managed by web.  
#[derive(Debug, Deserialize, Clone)]
pub struct OpensimPaths {
    pub bin_path: PathBuf,
    pub database_path: Option<PathBuf>,
}

/// Plugin configuration
#[derive(Debug, Deserialize, Clone)]
pub struct Plugins {
    pub plugins_repo: String,
    pub bans: Bans,
    pub reports: Reports,
}
impl Plugins {
    /// checks if plugins are enabled.
    /// if they are, you must have opensim.opensim_bin_path set.
    pub fn any_enabled(&self) -> bool {
        self.bans.enabled || self.reports.enabled
    }
}
/// Bans plugin configuration
#[derive(Debug, Deserialize, Clone)]
pub struct Bans {
    pub enabled: bool,
    pub db_path: PathBuf,
}

/// Reports plugin configuration
#[derive(Debug, Deserialize, Clone)]
pub struct Reports {
    pub enabled: bool,
    pub db_path: PathBuf,
}

/// Session data for the logged-in user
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

const CONFIG_YML: &str = include_str!("../config.yml");
const SESSION_KEY: &str = include_str!("../.session_key.txt");

async fn fetch_users_online(
    client: &reqwest::Client,
    config: &SiteConfig,
) -> anyhow::Result<usize> {
    let stats_url = format!(
        "{}:{}/SStats/activeconnectionsajax.html",
        config.grid.grid_url, config.grid.http_port
    );

    let body = client.get(&stats_url).send().await?.text().await?;
    let presences = body.matches("Position:").count();
    Ok(presences)
}

async fn serve_index(
    session: Session,
    config: web::Data<SiteConfig>,
    status: web::Data<GridStatus>,
    client: web::Data<reqwest::Client>,
) -> HttpResponse {
    serve_file("index.html", &session, &config, &status, &client).await
}

async fn serve_page(
    path: Path<String>,
    session: Session,
    config: web::Data<SiteConfig>,
    status: web::Data<GridStatus>,
    client: web::Data<reqwest::Client>,
) -> HttpResponse {
    let mut target = path.into_inner();
    if target.is_empty() || target.ends_with('/') {
        target.push_str("index.html");
    } else if !target.contains('.') {
        target.push_str("/index.html");
    }
    serve_file(&target, &session, &config, &status, &client).await
}

async fn serve_file(
    target: &str,
    session: &Session,
    config: &web::Data<SiteConfig>,
    status: &GridStatus,
    client: &reqwest::Client,
) -> HttpResponse {
    let viewer = current_user(session);

    // if the grid is down, don't serve any pages. only serve static files so js and css work.
    let target = if status.is_available() || is_asset(target) {
        target
    } else {
        "grid_unavailable/index.html"
    };

    if !is_allowed_path(target, viewer.as_ref()) {
        return HttpResponse::Forbidden().finish();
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

    let body = if html.contains("__USERS_ONLINE__") {
        let online = match fetch_users_online(client, config).await {
            Ok(n) => n,
            Err(e) => {
                log::warn!("failed to fetch users online: {e:#}");
                0
            }
        };
        html.replace("__USERS_ONLINE__", &online.to_string())
    } else {
        html.into_owned()
    };

    render_page(&body, viewer.as_ref(), config)
}

fn is_asset(path: &str) -> bool {
    matches!(
        path.rsplit('.').next(),
        Some("css" | "js" | "svg" | "png" | "jpg" | "jpeg" | "woff2" | "json")
    )
}

/// Check if the user has the correct user level to access the page
fn is_allowed_path(path: &str, viewer: Option<&UserSession>) -> bool {
    let min = if under(path, "admin") {
        Some(Permission::Admin)
    } else if under(path, "moderation") || under(path, "bans") {
        Some(Permission::Moderator)
    } else {
        None
    };
    match min {
        None => true,
        Some(min) => viewer.map(|u| u.permissions.at_least(min)).unwrap_or(false),
    }
}
fn under(path: &str, prefix: &str) -> bool {
    path.split('/')
        .next()
        .unwrap_or("")
        .eq_ignore_ascii_case(prefix)
}

/// set content type for files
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

// set up custom rate limit page.
// it's cute. this is necessary.
#[derive(Clone)]
struct RateLimitKeyExtractor;
impl KeyExtractor for RateLimitKeyExtractor {
    type Key = std::net::IpAddr;
    type KeyExtractionError = SimpleKeyExtractionError<&'static str>;

    fn extract(&self, req: &ServiceRequest) -> Result<Self::Key, Self::KeyExtractionError> {
        PeerIpKeyExtractor.extract(req)
    }

    fn exceed_rate_limit_response(
        &self,
        _negative: &NotUntil<QuantaInstant>,
        mut response: HttpResponseBuilder,
    ) -> HttpResponse {
        let body = JekyllAssets::get("rate_limit/index.html")
            .map(|file| file.data.into_owned())
            .unwrap_or_else(|| {
                b"<h1>Too many requests</h1><p>Please try again shortly.</p>".to_vec()
            });

        response
            .status(StatusCode::TOO_MANY_REQUESTS)
            .content_type("text/html; charset=utf-8")
            .body(body)
    }
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    //session db.
    //this contains all of the users, web-level bans, and other things required for running the site.
    let db_path = concat!(env!("CARGO_MANIFEST_DIR"), "/.session.db");
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect(&format!("sqlite://{db_path}?mode=rwc"))
        .await
        .expect("failed to open SQLite database");

    // run the sqlite migrations
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("failed to run migrations");

    // validate the site conf
    let mut cfg: SiteConfig = serde_yaml::from_str(CONFIG_YML).expect("invalid config.yml");
    cfg.resolve_and_validate().expect("invalid config.yml");

    // ensure all accounts on the grid are registered with the web ui.
    // Retrieve all users from opensim and if they are not in the db, send them an email to link
    // their account
    if cfg.import_users
        && let Some(opensim_db) = cfg.db.as_ref()
    {
        match import_opensim_users(opensim_db, &pool, &cfg, SESSION_KEY.trim()).await {
            Ok(stats) => {
                log::info!(
                    "OpenSim user import complete: {} imported, {} skipped, \
                 {} emails sent, {} email failures",
                    stats.imported,
                    stats.skipped,
                    stats.emails_sent,
                    stats.email_failures,
                );
            }
            Err(e) => {
                log::error!("OpenSim user import failed: {e:#}");
                std::process::exit(1);
            }
        }
    }

    // If the sim is a managed sim, configure the INI for the db and enabling hypergrid.
    // if there is no DB configured in the config, this returns the password to be used when
    // launching the db in the managed sim section.
    let db_password = if cfg.enable_ini_editing
        && let Some(opensim) = &cfg.opensim
    {
        match initialize_ini(
            &opensim.bin_path,
            &cfg.grid,
            &cfg.console,
            &cfg.base_url,
            &cfg.db,
            &cfg.grid_name,
        ) {
            Ok(password) => password,
            Err(e) => {
                log::error!("Failed to set up opensim INI files: {e}");
                None
            }
        }
    } else {
        None
    };

    // if ini editing is enabled, run the plugin manager to install and set up those ini files
    if cfg.enable_ini_editing
        && let Some(plugins) = &cfg.plugins
        && plugins.any_enabled()
    {
        // the config has already been validated, so this unwrap is safe
        if let Err(e) = plugin_manager(
            plugins.clone(),
            cfg.opensim.as_ref().unwrap().bin_path.clone(),
        ) {
            log::error!("OpenSim plugin initialization failed: {e:#}");
            std::process::exit(1);
        }
    }

    // if manage sim is enabled, begin running the opensim, robust, and mariadb processes.
    let _opensim_processes = if cfg.manage_sim {
        let opensim = cfg.opensim.as_ref().expect("validated opensim config");

        // if the db password was not generated by enable_ini_editing, return a failure
        // this should technically not be possible due to the validation
        match initialize_opensim(opensim, cfg.db.as_ref(), db_password.as_ref()) {
            Ok(processes) => Some(processes),
            Err(e) => {
                log::error!("OpenSim process initialization failed: {e:#}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    // create the http client with a 10 second timeout
    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("failed to build HTTP client");

    // check if the robust instance from the config is accessible
    let grid_url = format!("{}:{}", cfg.grid.grid_url, cfg.grid.grid_port);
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

    start_grid_monitor(http_client.clone(), grid_url.clone(), grid_status.clone());

    let site_config = web::Data::new(cfg);

    let secret_string = SESSION_KEY.trim().to_string();
    let session_key = Key::from(secret_string.as_bytes());
    let token_key = web::Data::new(secret_string);

    let admin_state = web::Data::new(AdminState {
        client: reqwest::Client::new(),
        config: site_config.clone(),
        sessions: Arc::new(Mutex::new(HashMap::new())),
    });

    // create a governor to ensure the site doesn't get DDOSsed
    let governor_conf = GovernorConfigBuilder::default()
        .key_extractor(RateLimitKeyExtractor)
        .seconds_per_request(2)
        .burst_size(20)
        .use_headers()
        .finish()
        .expect("invalid governor config");

    HttpServer::new(move || {
        let mut app = App::new()
            .app_data(site_config.clone())
            .app_data(token_key.clone())
            .app_data(admin_state.clone())
            .app_data(web::Data::new(pool.clone()))
            .app_data(web::Data::new(http_client.clone()))
            .app_data(web::Data::new(grid_url.clone()))
            .app_data(web::Data::new(grid_status.clone()))
            .wrap(Governor::new(&governor_conf))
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
            .configure(routes::moderation::configure)
            .configure(routes::administration::configure);
        if let Some(plugins) = &site_config.plugins {
            if plugins.bans.enabled {
                app = app.configure(plugins::bans::configure(plugins.bans.db_path.clone()));
            }
            if plugins.reports.enabled {
                app = app.configure(plugins::reports::configure(plugins.reports.db_path.clone()));
            }
        }

        app.route("/health", web::get().to(health))
            .route("/", web::get().to(serve_index))
            .route("/{path:.*}", web::get().to(serve_page))
    })
    .bind(("0.0.0.0", 8080))?
    .run()
    .await
}
