use crate::{
    SiteConfig,
    db::{BanRow, delete_ban, list_bans_page},
    render_page,
    routes::auth::RequireModerator,
};
use actix_web::{
    HttpResponse,
    web::{self},
};
use log::error;
use serde::Deserialize;
use sqlx::{FromRow, SqlitePool, sqlite::SqlitePoolOptions};
use std::path::PathBuf;

const JEKYLL_PLUGINS_BANS_HYPERGRID: &str = "plugins/bans/hypergrid/index.html";
const JEKYLL_PLUGINS_BANS_EMAIL: &str = "plugins/bans/email/index.html";

const USER_ROW_TPL: &str = include_str!("../../site/_includes/moderation/user_ban_row.html");
const IP_ROW_TPL: &str = include_str!("../../site/_includes/moderation/ip_ban_row.html");
const GRID_ROW_TPL: &str = include_str!("../../site/_includes/moderation/grid_ban_row.html");
const HARDWARE_ROW_TPL: &str =
    include_str!("../../site/_includes/moderation/hardware_ban_row.html");
const HYPERGRID_USER_ROW_TPL: &str =
    include_str!("../../site/_includes/moderation/hypergrid_user_row.html");

const EMAIL_DOMAIN_ROW_TPL: &str =
    include_str!("../../site/_includes/moderation/email_domain_ban_row.html");
const EMAIL_ROW_TPL: &str = include_str!("../../site/_includes/moderation/email_ban_row.html");
const PAGER_TPL: &str = include_str!("../../site/_includes/moderation/pager.html");

const PATH_HYPERGRID: &str = "/plugins/bans/hypergrid";
const PATH_EMAIL: &str = "/plugins/bans/email";
const PATH_BANS_DELETE: &str = "/plugins/bans/delete";

const PER_PAGE: i64 = 25;

pub fn configure(bans_db_path: PathBuf) -> impl FnOnce(&mut web::ServiceConfig) {
    move |cfg| {
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_lazy(&format!("sqlite://{}?mode=rw", bans_db_path.display()))
            .expect("invalid bans database URL");

        cfg.app_data(web::Data::new(pool)).service(
            web::scope("/plugins/bans")
                .route("/hypergrid", web::get().to(moderation_hypergrid))
                .route("/email", web::get().to(moderation_email))
                .route("/create", web::post().to(moderation_create_ban))
                .route("/delete", web::post().to(moderation_delete_ban)),
        );
    }
}

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    #[serde(default = "default_page")]
    pub page: i64,
}

fn default_page() -> i64 {
    1
}

#[derive(Debug, FromRow)]
struct HypergridUser {
    user_id: Option<String>,
    ip: Option<String>,
    id0: Option<String>,
    grid: Option<String>,
    created_at: String,
}

async fn list_hypergrid_users_page(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
) -> Result<(Vec<HypergridUser>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_log")
        .fetch_one(pool)
        .await?;

    let users = sqlx::query_as::<_, HypergridUser>(
        "SELECT user_id, ip, id0, grid, created_at
         FROM user_log
         ORDER BY created_at DESC, id DESC
         LIMIT ?1 OFFSET ?2",
    )
    .bind(per_page)
    .bind(page.saturating_sub(1).saturating_mul(per_page))
    .fetch_all(pool)
    .await?;

    Ok((users, total))
}

fn render_hypergrid_user(user: &HypergridUser) -> String {
    HYPERGRID_USER_ROW_TPL
        .replace(
            "__USER_ID__",
            &esc(user.user_id.as_deref().unwrap_or("Unknown")),
        )
        .replace(
            "__IP_ADDRESS__",
            &esc(user.ip.as_deref().unwrap_or("Unknown")),
        )
        .replace("__ID0__", &esc(user.id0.as_deref().unwrap_or("Unknown")))
        .replace("__GRID__", &esc(user.grid.as_deref().unwrap_or("Unknown")))
        .replace("__LAST_ACCESS__", &esc(&user.created_at))
}

pub async fn moderation_hypergrid(
    actor: RequireModerator,
    query: web::Query<PageQuery>,
    config: web::Data<SiteConfig>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let page = query.page.max(1);

    let hypergrid_users = match list_hypergrid_users_page(pool.get_ref(), page, PER_PAGE).await {
        Ok(result) => result,
        Err(e) => {
            error!("moderation_hypergrid: failed loading Hypergrid users: {e}");

            return HttpResponse::InternalServerError().body("Could not load Hypergrid users");
        }
    };

    let hypergrid_user_rows: String = hypergrid_users
        .0
        .iter()
        .map(render_hypergrid_user)
        .collect();

    let types = [
        ("user", "user"),
        ("ip", "ip"),
        ("grid", "grid"),
        ("id0", "hardware"),
    ];

    let mut sections = Vec::with_capacity(types.len());

    for (ban_type, _) in types {
        match list_bans_page(pool.get_ref(), ban_type, page, PER_PAGE).await {
            Ok(result) => sections.push(result),
            Err(e) => {
                error!("moderation_hypergrid: failed loading {ban_type} bans: {e}");

                return HttpResponse::InternalServerError().body("Could not load bans");
            }
        }
    }

    let user_rows: String = sections[0].0.iter().map(render_user_ban).collect();
    let ip_rows: String = sections[1].0.iter().map(render_ip_ban).collect();
    let grid_rows: String = sections[2].0.iter().map(render_grid_ban).collect();
    let hardware_rows: String = sections[3].0.iter().map(render_hardware_ban).collect();

    let Some(shell) = crate::JekyllAssets::get(JEKYLL_PLUGINS_BANS_HYPERGRID) else {
        error!(
            "moderation_hypergrid: {} template missing",
            JEKYLL_PLUGINS_BANS_HYPERGRID
        );

        return HttpResponse::InternalServerError().body("Moderation hypergrid template missing");
    };

    let mut html = String::from_utf8_lossy(&shell.data)
        // Hypergrid connection history.
        .replace("__HYPERGRID_USER_COUNT__", &hypergrid_users.1.to_string())
        .replace("__HYPERGRID_USER_ROWS__", &hypergrid_user_rows)
        // Ban counts.
        .replace("__USER_BAN_COUNT__", &sections[0].1.to_string())
        .replace("__IP_BAN_COUNT__", &sections[1].1.to_string())
        .replace("__GRID_BAN_COUNT__", &sections[2].1.to_string())
        .replace("__HARDWARE_BAN_COUNT__", &sections[3].1.to_string())
        // Ban rows.
        .replace("__BANNED_USER_ROWS__", &user_rows)
        .replace("__BANNED_IP_ROWS__", &ip_rows)
        .replace("__BANNED_GRID_ROWS__", &grid_rows)
        .replace("__BANNED_HARDWARE_ROWS__", &hardware_rows);

    // Pagination.
    html = html
        .replace(
            "<!--HYPERGRID_USER_PAGER-->",
            &render_pager(page, hypergrid_users.1, PATH_HYPERGRID),
        )
        .replace(
            "<!--USER_BAN_PAGER-->",
            &render_pager(page, sections[0].1, PATH_HYPERGRID),
        )
        .replace(
            "<!--IP_BAN_PAGER-->",
            &render_pager(page, sections[1].1, PATH_HYPERGRID),
        )
        .replace(
            "<!--GRID_BAN_PAGER-->",
            &render_pager(page, sections[2].1, PATH_HYPERGRID),
        )
        .replace(
            "<!--HARDWARE_BAN_PAGER-->",
            &render_pager(page, sections[3].1, PATH_HYPERGRID),
        );

    render_page(&html, Some(&actor.0), config)
}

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
    let ban_type = match form.ban_type.as_str() {
        "user" => BanType::User,
        "ip" => BanType::Ip,
        "id0" => BanType::Id0,
        "grid" => BanType::Grid,
        _ => {
            return HttpResponse::BadRequest().body("Invalid ban type");
        }
    };

    let value = form.ban_value.trim();

    if value.is_empty() {
        return HttpResponse::BadRequest().body("Ban value cannot be empty");
    }

    let reason = form
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty());

    match create_ban(
        pool.get_ref(),
        ban_type,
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

            HttpResponse::InternalServerError().body("Could not create ban")
        }
    }
}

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

pub async fn moderation_email(
    actor: RequireModerator,
    query: web::Query<PageQuery>,
    pool: web::Data<SqlitePool>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let page = query.page.max(1);

    let domain = match list_bans_page(pool.get_ref(), "email_domain", page, PER_PAGE).await {
        Ok(result) => result,
        Err(e) => {
            error!("moderation_email: failed loading email domain bans: {e}");

            return HttpResponse::InternalServerError().body("Could not load email domain bans");
        }
    };

    let email = match list_bans_page(pool.get_ref(), "email", page, PER_PAGE).await {
        Ok(result) => result,
        Err(e) => {
            error!("moderation_email: failed loading email bans: {e}");

            return HttpResponse::InternalServerError().body("Could not load email bans");
        }
    };

    let domain_rows: String = domain.0.iter().map(render_email_domain_ban).collect();
    let email_rows: String = email.0.iter().map(render_email_ban).collect();

    let Some(shell) = crate::JekyllAssets::get(JEKYLL_PLUGINS_BANS_EMAIL) else {
        error!(
            "moderation_email: {} template missing",
            JEKYLL_PLUGINS_BANS_EMAIL
        );

        return HttpResponse::InternalServerError().body("Moderation email template missing");
    };

    let html = String::from_utf8_lossy(&shell.data)
        .replace("__EMAIL_DOMAIN_BAN_COUNT__", &domain.1.to_string())
        .replace("__EMAIL_BAN_COUNT__", &email.1.to_string())
        .replace("__BANNED_EMAIL_DOMAIN_ROWS__", &domain_rows)
        .replace("__BANNED_EMAIL_ROWS__", &email_rows)
        .replace(
            "<!--EMAIL_DOMAIN_BAN_PAGER-->",
            &render_pager(page, domain.1, PATH_EMAIL),
        )
        .replace(
            "<!--EMAIL_BAN_PAGER-->",
            &render_pager(page, email.1, PATH_EMAIL),
        );

    render_page(&html, Some(&actor.0), config)
}

fn render_user_ban(ban: &BanRow) -> String {
    render_ban_row(USER_ROW_TPL, ban, "__USER_ID__", "__USER_NAME__")
}

fn render_ip_ban(ban: &BanRow) -> String {
    render_ban_row(IP_ROW_TPL, ban, "__IP_ADDRESS__", "__IP_ADDRESS__")
}

fn render_grid_ban(ban: &BanRow) -> String {
    render_ban_row(GRID_ROW_TPL, ban, "__GRID_ORIGIN__", "__GRID_NAME__")
}

fn render_hardware_ban(ban: &BanRow) -> String {
    render_ban_row(HARDWARE_ROW_TPL, ban, "__HARDWARE_ID__", "__HARDWARE_ID__")
}

fn render_email_domain_ban(ban: &BanRow) -> String {
    render_ban_row(
        EMAIL_DOMAIN_ROW_TPL,
        ban,
        "__EMAIL_DOMAIN__",
        "__EMAIL_DOMAIN__",
    )
}

fn render_email_ban(ban: &BanRow) -> String {
    render_ban_row(EMAIL_ROW_TPL, ban, "__EMAIL_ADDRESS__", "__EMAIL_ADDRESS__")
}

fn render_ban_row(
    template: &str,
    ban: &BanRow,
    value_placeholder: &str,
    display_placeholder: &str,
) -> String {
    let value = esc(&ban.ban_value);

    let reason = ban
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
        .map(esc)
        .unwrap_or_else(|| "No reason provided".into());

    let created = fmt_ts(ban.created_at);

    let expires = ban
        .expires_at
        .as_deref()
        .map(esc)
        .unwrap_or_else(|| "Never".into());

    let actions = format!(
        r#"
        <div class="moderation-actions">
            <form action="{action}" method="POST"
                  onsubmit="return confirm('Remove this ban?');">
                <input type="hidden" name="ban_id" value="{ban_id}">
                <input type="hidden" name="ban_type" value="{ban_type}">
                <button type="submit" class="button-danger">
                    Remove Ban
                </button>
            </form>
        </div>
        "#,
        action = PATH_BANS_DELETE,
        ban_id = ban.id,
        ban_type = esc(&ban.ban_type),
    );

    template
        .replace(value_placeholder, &value)
        .replace(display_placeholder, &value)
        .replace("__BAN_ID__", &ban.id.to_string())
        .replace("__BAN_TYPE__", &esc(&ban.ban_type))
        .replace("__BAN_VALUE__", &value)
        .replace("__BAN_REASON__", &reason)
        .replace("__BAN_CREATED__", &created)
        .replace("__BAN_EXPIRES__", &expires)
        .replace(
            "__CREATED_BY__",
            &ban.created_by
                .map(|id| id.to_string())
                .unwrap_or_else(|| "Unknown".into()),
        )
        .replace("__ACTIONS__", &actions)
}

fn render_pager(current: i64, total_items: i64, base_path: &str) -> String {
    let last = ((total_items + PER_PAGE - 1) / PER_PAGE).max(1);

    if last == 1 {
        return String::new();
    }

    let current = current.clamp(1, last);

    let previous = if current > 1 {
        format!(
            r#"<a class="page-btn" href="{base}?page={page}" rel="prev">‹ Prev</a>"#,
            base = base_path,
            page = current - 1,
        )
    } else {
        r#"<span class="page-btn is-disabled" aria-disabled="true">‹ Prev</span>"#.to_string()
    };

    let next = if current < last {
        format!(
            r#"<a class="page-btn" href="{base}?page={page}" rel="next">Next ›</a>"#,
            base = base_path,
            page = current + 1,
        )
    } else {
        r#"<span class="page-btn is-disabled" aria-disabled="true">Next ›</span>"#.to_string()
    };

    PAGER_TPL
        .replace("__PREV__", &previous)
        .replace("__NEXT__", &next)
        .replace("__CURRENT__", &current.to_string())
        .replace("__LAST__", &last.to_string())
}

fn esc(value: &str) -> String {
    html_escape::encode_text(value).into_owned()
}

fn fmt_ts(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0)
        .map(|date| date.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "—".into())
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
    fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Ip => "ip",
            Self::Id0 => "id0",
            Self::Grid => "grid",
        }
    }
}

pub async fn create_ban(
    pool: &SqlitePool,
    ban_type: BanType,
    value: &str,
    reason: Option<&str>,
    created_by: Option<i64>,
    expires_at: Option<&str>,
) -> Result<(), sqlx::Error> {
    crate::db::create_ban(
        pool,
        ban_type.as_str(),
        value,
        reason,
        created_by,
        expires_at,
    )
    .await
}
