pub mod bans_db;
pub mod bans_templates;

use crate::{
    RedirectTarget, SiteConfig,
    main_templates::{PER_PAGE, PageQuery},
    notices::{AppError, redirect_with_error},
    plugins::bans::{
        bans_db::{create_ban, delete_ban, list_bans_page, list_hypergrid_users_page},
        bans_templates::render_hypergrid_page,
    },
    render_page,
    routes::login::auth::RequireModerator,
};
use actix_web::{
    HttpResponse,
    web::{self},
};
use log::error;
use serde::Deserialize;
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
use std::path::PathBuf;

const PATH_HYPERGRID: &str = "/plugins/bans/hypergrid";

pub fn configure(bans_db_path: PathBuf) -> impl FnOnce(&mut web::ServiceConfig) {
    move |cfg| {
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_lazy(&format!("sqlite://{}?mode=rw", bans_db_path.display()))
            .expect("invalid bans database URL");

        cfg.service(
            web::scope("/plugins/bans")
                .app_data(web::Data::new(pool))
                .route("/hypergrid", web::get().to(moderation_hypergrid))
                .route("/create", web::post().to(moderation_create_ban))
                .route("/delete", web::post().to(moderation_delete_ban)),
        );
    }
}

/// Type of ban.
#[derive(Debug, Clone, Copy)]
pub enum BanType {
    /// User is banned.
    User,
    /// IP address is banned.
    Ip,
    /// Unique hardware fingerprint reported by viewers is banned.
    Id0,
    /// Origin grid is banned.
    Grid,
}
impl BanType {
    fn from_form(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "ip" => Some(Self::Ip),
            "id0" => Some(Self::Id0),
            "grid" => Some(Self::Grid),
            _ => None,
        }
    }

    fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Ip => "ip",
            Self::Id0 => "id0",
            Self::Grid => "grid",
        }
    }
}

pub async fn moderation_hypergrid(
    actor: RequireModerator,
    query: web::Query<PageQuery>,
    config: web::Data<SiteConfig>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let page = query.page.max(1);

    // retrieve hypergrid users from the endpoint.
    // this retrieves a single page of users
    let hypergrid_users = match list_hypergrid_users_page(pool.get_ref(), page, PER_PAGE).await {
        Ok(result) => result,
        Err(e) => {
            error!("moderation_hypergrid: failed loading Hypergrid users: {e}");

            return HttpResponse::InternalServerError().body("Could not load Hypergrid users");
        }
    };

    let types = ["user", "ip", "grid", "id0"];

    let mut sections = Vec::with_capacity(types.len());

    // retrieve one page of bans for each different type of ban
    for ban_type in types {
        match list_bans_page(pool.get_ref(), ban_type, page, PER_PAGE).await {
            Ok(result) => sections.push(result),
            Err(e) => {
                error!("moderation_hypergrid: failed loading {ban_type} bans: {e}");

                return HttpResponse::InternalServerError().body("Could not load bans");
            }
        }
    }

    // render the hypergrid ban page with the users and the bans
    let html = match render_hypergrid_page(&hypergrid_users, &sections, page) {
        Ok(html) => html,
        Err(e) => {
            error!("moderation_hypergrid: {e}");

            return HttpResponse::InternalServerError()
                .body("Moderation hypergrid template missing");
        }
    };

    render_page(&html, Some(&actor.0), &config)
}

/// create a new ban,
#[derive(Debug, Deserialize)]
pub struct CreateBanForm {
    pub ban_type: String,
    pub ban_value: String,
    pub reason: Option<String>,
}
pub async fn moderation_create_ban(
    actor: RequireModerator,
    form: web::Form<CreateBanForm>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let ban_type = match BanType::from_form(&form.ban_type) {
        Some(ban_type) => ban_type,
        None => {
            return redirect_with_error(RedirectTarget::HypergridBans, AppError::InvalidBanType);
        }
    };

    let value = form.ban_value.trim();

    if value.is_empty() {
        return redirect_with_error(RedirectTarget::HypergridBans, AppError::EmptyBanValue);
    }

    if let Err(error) = validate_ban_value(ban_type, value) {
        return redirect_with_error(RedirectTarget::HypergridBans, error);
    }

    let reason = form
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty());

    match create_ban(
        pool.get_ref(),
        ban_type.as_str(),
        value,
        reason,
        Some(actor.0.id),
        None,
    )
    .await
    {
        Ok(()) => HttpResponse::SeeOther()
            .append_header(("Location", PATH_HYPERGRID))
            .finish(),

        Err(e) => {
            error!("moderation_create_ban: failed creating ban: {e}");

            redirect_with_error(RedirectTarget::HypergridBans, AppError::DbError)
        }
    }
}

/// validate the input against the possible ban types
fn validate_ban_value(ban_type: BanType, value: &str) -> Result<(), AppError> {
    match ban_type {
        BanType::User => uuid::Uuid::parse_str(value)
            .map(|_| ())
            .map_err(|_| AppError::InvalidUserId),

        BanType::Ip => value
            .parse::<std::net::IpAddr>()
            .map(|_| ())
            .map_err(|_| AppError::InvalidIpAddress),

        BanType::Id0 => {
            if value.trim().is_empty() {
                Err(AppError::InvalidId0)
            } else {
                Ok(())
            }
        }

        BanType::Grid => {
            let url = url::Url::parse(value).map_err(|_| AppError::InvalidGridUrl)?;

            if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
                return Err(AppError::InvalidGridUrl);
            }

            Ok(())
        }
    }
}

/// delete a ban from the db
#[derive(Debug, Deserialize)]
pub struct DeleteBanForm {
    pub ban_id: i64,
}
pub async fn moderation_delete_ban(
    _actor: RequireModerator,
    form: web::Form<DeleteBanForm>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    match delete_ban(pool.get_ref(), form.ban_id).await {
        Ok(true) => HttpResponse::SeeOther()
            .append_header(("Location", PATH_HYPERGRID))
            .finish(),

        Ok(false) => HttpResponse::NotFound().body("Ban not found"),

        Err(e) => {
            error!("moderation_delete_ban: failed deleting ban: {e}");

            HttpResponse::InternalServerError().body("Could not delete ban")
        }
    }
}
