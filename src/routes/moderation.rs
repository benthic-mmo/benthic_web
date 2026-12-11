use actix_web::{HttpResponse, web};
use log::{error, info};
use reqwest::Client;
use serde::Deserialize;
use sqlx::SqlitePool;
use url::Url;

use crate::{
    Permission, RedirectTarget, SignupStatus, SiteConfig, UserSession,
    db::{
        self, EmailBanRow, create_email_ban, create_email_domain_ban, delete_email_ban,
        delete_email_domain_ban, get_grid_principal_id, list_email_bans_page,
        list_email_domain_bans_page,
    },
    grid::accounts::{opensim_disable_account, opensim_enable_account},
    notices::{
        AppError::{
            self, BadRequest, DbError, FailedToDeleteSimAccount, FailedToEnableSimAccount,
            Forbidden, NotFound, RoleUnchanged, ServerError,
        },
        AppInfo::{
            AlreadyVerified, ApprovalSent, LoginAlreadyDisabled, LoginAlreadyEnabled,
            LoginDisabled, LoginEnabled, ResetLinkSet, RoleUpdated, UserDeleted,
            UserMarkedForDeletion,
        },
        redirect_with_error, redirect_with_info,
    },
    render_page,
    routes::{
        auth::RequireModerator,
        email::{
            ChallengeEmailType::{Confirmation, PasswordReset},
            send_challenge_email,
        },
    },
};

const USER_ROW_TPL: &str = include_str!("../../site/_includes/moderation/user.html");
const USER_ACTIONS_TPL: &str = include_str!("../../site/_includes/moderation/user_actions.html");
const PENDING_ROW_TPL: &str = include_str!("../../site/_includes/moderation/user_request.html");
const PENDING_PANEL_TPL: &str =
    include_str!("../../site/_includes/moderation/pending_requests.html");
const USER_PAGER_TPL: &str = include_str!("../../site/_includes/moderation/user_pager.html");

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/moderation")
            .route("/users", web::get().to(admin_users))
            .route("/users/approve", web::post().to(mod_approve_user))
            .route("/users/delete", web::post().to(mod_delete_user))
            .route("/users/reset_password", web::post().to(mod_reset_password))
            .route("/users/disable_login", web::post().to(mod_disable_login))
            .route("/users/role", web::post().to(mod_set_role))
            .route("/email", web::get().to(moderation_email))
            .route("/email/bans/delete", web::post().to(email_delete_ban))
            .route("/email/bans/create", web::post().to(email_create_ban)),
    );
}

#[derive(Deserialize)]
pub struct PageQuery {
    #[serde(default = "one")]
    pub page: i64,
}
fn one() -> i64 {
    1
}

const PER_PAGE: i64 = 25;

pub async fn admin_users(
    actor: RequireModerator,
    q: web::Query<PageQuery>,
    pool: web::Data<SqlitePool>,
    cfg: web::Data<SiteConfig>,
) -> HttpResponse {
    let now = chrono::Utc::now().timestamp();

    let users_page = match db::list_users_page(pool.get_ref(), q.page.max(1), PER_PAGE).await {
        Ok(p) => p,
        Err(e) => {
            error!("admin_users: users query failed: {e}");
            return HttpResponse::InternalServerError().body("could not load users");
        }
    };

    let pending = if cfg.signups_allowed == SignupStatus::Request {
        match db::list_pending_for_admin(pool.get_ref()).await {
            Ok(p) => p,
            Err(e) => {
                error!("admin_users: pending query failed: {e}");
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    let user_rows: String = users_page
        .items
        .iter()
        .map(|u| render_user_row(u, &actor.0, now))
        .collect();

    let pending_rows: String = pending
        .iter()
        .map(|u| render_pending_row(u, &actor.0))
        .collect();

    let pending_panel = if cfg.signups_allowed == SignupStatus::Request {
        PENDING_PANEL_TPL
            .replace("__PENDING_COUNT__", &pending.len().to_string())
            .replace("__PENDING_ROWS__", &pending_rows)
    } else {
        String::new()
    };

    let Some(shell) = crate::JekyllAssets::get("moderation/users/index.html") else {
        return HttpResponse::InternalServerError().body("moderation/users/index.html missing");
    };
    let html = String::from_utf8_lossy(&shell.data)
        .replace("__USER_COUNT__", &users_page.total.to_string())
        .replace("__USER_ROWS__", &user_rows)
        .replace("<!--PENDING_REQUESTS-->", &pending_panel)
        .replace(
            "<!--USER_PAGER-->",
            &render_pager(
                users_page.page,
                users_page.total,
                PER_PAGE,
                "/moderation/users",
            ),
        );

    render_page(&html, Some(&actor.0), cfg)
}

fn render_user_row(u: &db::AdminUserRow, viewer: &UserSession, now: i64) -> String {
    let full_name = format!("{} {}", u.first_name, u.last_name);

    let (sel_admin, sel_mod, sel_user) = match Permission::from_db(u.role) {
        Permission::Admin => (" selected", "", ""),
        Permission::Moderator => ("", " selected", ""),
        Permission::User => ("", "", " selected"),
    };

    let pending_deletion = u.mark_for_deletion.is_some();

    let row_class = if pending_deletion {
        "is-pending-deletion"
    } else {
        ""
    };

    let deletion_badge = if pending_deletion {
        r#"<span class="badge badge-warning">pending deletion</span>"#
    } else {
        ""
    };

    let (enabled_toggle, enabled_label, enabled_class, login_confirm) = if u.enabled {
        (
            "0",
            "Disable Login",
            "danger",
            r#"onsubmit="return confirm('Disable login for this user? Password is kept; login is blocked until re-enabled.');""#,
        )
    } else {
        ("1", "Enable Login", "success", "")
    };

    let login_badge = if u.enabled {
        ""
    } else {
        r#"<span class="badge badge-danger">disabled</span>"#
    };

    let actions = if pending_deletion || !can_moderate(viewer, u.role, u.id) {
        String::new()
    } else {
        USER_ACTIONS_TPL
            .replace("__USER_ID__", &u.id.to_string())
            .replace("__USER_NAME__", &esc(&full_name))
            .replace("__ROLE_ADMIN_SEL__", sel_admin)
            .replace("__ROLE_MOD_SEL__", sel_mod)
            .replace("__ROLE_USER_SEL__", sel_user)
            .replace("__ENABLED_TOGGLE__", enabled_toggle)
            .replace("__ENABLED_LABEL__", enabled_label)
            .replace("__ENABLED_CLASS__", enabled_class)
            .replace("__LOGIN_CONFIRM__", login_confirm)
    };

    USER_ROW_TPL
        .replace("__USER_ID__", &u.id.to_string())
        .replace("__USER_NAME__", &esc(&full_name))
        .replace("__USER_EMAIL__", &esc(&u.email))
        .replace("__USER_ROLE__", role_name(u.role))
        .replace("__LOGIN_CLASS__", login_class(u.last_login, now))
        .replace("__LAST_LOGIN__", &fmt_ts(u.last_login))
        .replace("__CREATED_AT__", &fmt_ts(Some(u.created_at)))
        .replace("__LOGIN_BADGE__", login_badge)
        .replace("__DELETION_BADGE__", deletion_badge)
        .replace("__ROW_CLASS__", row_class)
        .replace("__ACTIONS__", &actions)
}

fn render_pending_row(u: &db::AdminUserRow, viewer: &UserSession) -> String {
    let full_name = format!("{} {}", u.first_name, u.last_name);
    let requested = fmt_ts(Some(u.created_at));

    let reason_html = match u.reason.as_deref() {
        Some(r) if !r.trim().is_empty() => {
            format!(r#"<p class="muted">"{}"</p>"#, esc(r))
        }
        _ => String::new(),
    };

    let (status_label, status_class) = if u.approved {
        ("awaiting email", "muted")
    } else {
        ("awaiting approval", "warning")
    };

    let can_act = can_moderate(viewer, u.role, u.id);

    let approve_hidden = if can_act && !u.approved { "" } else { "hidden" };
    let reject_hidden = if can_act { "" } else { "hidden" };
    let approved_label_hidden = if u.approved { "" } else { "hidden" };

    PENDING_ROW_TPL
        .replace("__USER_ID__", &u.id.to_string())
        .replace("__USER_NAME__", &esc(&full_name))
        .replace("__USER_EMAIL__", &esc(&u.email))
        .replace("__REQUESTED_AT__", &requested)
        .replace("__REQUEST_REASON__", &reason_html)
        .replace("__STATUS_LABEL__", status_label)
        .replace("__STATUS_CLASS__", status_class)
        .replace("__APPROVE_HIDDEN__", approve_hidden)
        .replace("__REJECT_HIDDEN__", reject_hidden)
        .replace("__APPROVED_LABEL_HIDDEN__", approved_label_hidden)
}

fn render_pager(current: i64, total_items: i64, per_page: i64, base_path: &str) -> String {
    let last = ((total_items + per_page - 1) / per_page).max(1);
    if last == 1 {
        return String::new();
    }
    let current = current.clamp(1, last);

    let prev = if current > 1 {
        format!(
            r#"<a class="page-btn" href="{base}?page={p}" rel="prev">‹ Prev</a>"#,
            base = base_path,
            p = current - 1,
        )
    } else {
        r#"<span class="page-btn is-disabled" aria-disabled="true">‹ Prev</span>"#.to_string()
    };

    let next = if current < last {
        format!(
            r#"<a class="page-btn" href="{base}?page={p}" rel="next">Next ›</a>"#,
            base = base_path,
            p = current + 1,
        )
    } else {
        r#"<span class="page-btn is-disabled" aria-disabled="true">Next ›</span>"#.to_string()
    };

    USER_PAGER_TPL
        .replace("__PREV__", &prev)
        .replace("__NEXT__", &next)
        .replace("__CURRENT__", &current.to_string())
        .replace("__LAST__", &last.to_string())
}

fn esc(s: &str) -> String {
    html_escape::encode_text(s).into_owned()
}

fn role_name(role: i64) -> &'static str {
    match Permission::from_db(role) {
        Permission::Admin => "Admin",
        Permission::Moderator => "Moderator",
        Permission::User => "User",
    }
}

fn login_class(last_login: Option<i64>, now: i64) -> &'static str {
    let Some(ts) = last_login else {
        return "login-never";
    };
    let days = (now - ts) / 86_400;
    match days {
        d if d < 7 => "login-fresh",
        d if d < 30 => "login-warm",
        d if d < 90 => "login-stale",
        _ => "login-cold",
    }
}

fn fmt_ts(ts: Option<i64>) -> String {
    match ts {
        Some(v) => chrono::DateTime::from_timestamp(v, 0)
            .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|| "—".into()),
        None => "—".into(),
    }
}

fn can_moderate(actor: &UserSession, target_role: i64, target_id: i64) -> bool {
    if actor.id == target_id {
        return false;
    }

    match actor.permissions {
        Permission::Admin => true,
        Permission::Moderator => Permission::from_db(target_role) == Permission::User,
        Permission::User => false,
    }
}

#[derive(Deserialize)]
pub struct TargetUserForm {
    pub user_id: i64,
}

pub async fn mod_delete_user(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    pool: web::Data<SqlitePool>,
    client: web::Data<Client>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let target = match db::find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_delete_user: find_by_id failed for {}: {e}",
                form.user_id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    let principal_id = match get_grid_principal_id(pool.get_ref(), target.id).await {
        Ok(Some(pid)) => Some(pid),
        Ok(None) => None,
        Err(e) => {
            error!(
                "mod_delete_user: grid principal lookup failed for {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if principal_id.is_some() {
        if let Err(e) = opensim_disable_account(&client, &pool, &config, target.id).await {
            error!(
                "mod_delete_user: OpenSim disable failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, FailedToDeleteSimAccount);
        }

        match sqlx::query(
            "UPDATE users
             SET mark_for_deletion = unixepoch(),
                 enabled = 0
             WHERE id = ?",
        )
        .bind(target.id)
        .execute(pool.get_ref())
        .await
        {
            Ok(result) if result.rows_affected() == 1 => {
                info!(
                    "mod_delete_user: user {} marked for deletion; OpenSim login disabled",
                    target.id
                );
                redirect_with_info(RedirectTarget::ModerationUsers, UserMarkedForDeletion)
            }
            Ok(_) => {
                error!(
                    "mod_delete_user: UPDATE affected != 1 rows for user {}",
                    target.id
                );
                redirect_with_error(RedirectTarget::ModerationUsers, DbError)
            }
            Err(e) => {
                error!(
                    "mod_delete_user: mark-for-deletion failed for user {}: {e}",
                    target.id
                );
                redirect_with_error(RedirectTarget::ModerationUsers, DbError)
            }
        }
    } else {
        match db::delete_user(pool.get_ref(), target.id).await {
            Ok(true) => redirect_with_info(RedirectTarget::ModerationUsers, UserDeleted),
            Ok(false) => redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
            Err(e) => {
                error!(
                    "mod_delete_user: delete_user failed for user {}: {e}",
                    target.id
                );
                redirect_with_error(RedirectTarget::ModerationUsers, DbError)
            }
        }
    }
}

pub async fn mod_reset_password(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let target = match db::find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_reset_password: find_by_id failed for {}: {e}",
                form.user_id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    let token = match confirm_email::generate_token_with_expiration(
        target.email.clone(),
        token_key.get_ref().clone(),
        3600,
    ) {
        Ok(t) => t,
        Err(e) => {
            error!(
                "mod_reset_password: token gen failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, ServerError);
        }
    };

    let email = match db::force_password_reset(pool.get_ref(), target.id, &token).await {
        Ok(Some(e)) => e,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_reset_password: force_password_reset failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    let url = format!(
        "{}/confirm?token={}",
        cfg.base_url.trim_end_matches('/'),
        token
    );
    if let Err(e) =
        send_challenge_email(&cfg, &email, &target.first_name, &url, PasswordReset).await
    {
        error!(
            "mod_reset_password: send failed for user {}: {e}",
            target.id
        );
        return redirect_with_error(RedirectTarget::ModerationUsers, ServerError);
    }

    redirect_with_info(RedirectTarget::ModerationUsers, ResetLinkSet)
}

#[derive(Deserialize)]
pub struct RoleForm {
    pub user_id: i64,
    pub role: i64,
}

pub async fn mod_set_role(
    actor: RequireModerator,
    form: web::Form<RoleForm>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    if !matches!(
        form.role,
        r if r == Permission::Admin as i64
            || r == Permission::Moderator as i64
            || r == Permission::User as i64
    ) {
        return redirect_with_error(RedirectTarget::ModerationUsers, BadRequest);
    }

    let target = match db::find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!("mod_set_role: find_by_id failed for {}: {e}", form.user_id);
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    if form.role <= (actor.0.permissions as i64) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    if form.role == target.role {
        return redirect_with_error(RedirectTarget::ModerationUsers, RoleUnchanged);
    }

    match db::set_role(pool.get_ref(), target.id, form.role).await {
        Ok(true) => redirect_with_info(RedirectTarget::ModerationUsers, RoleUpdated),
        Ok(false) => redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!("mod_set_role: set_role failed for user {}: {e}", target.id);
            redirect_with_error(RedirectTarget::ModerationUsers, DbError)
        }
    }
}

pub async fn mod_approve_user(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let target = match db::find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_approve_user: find_by_id failed for {}: {e}",
                form.user_id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    match approve_and_send(&cfg, pool.get_ref(), token_key.get_ref(), &target).await {
        Ok(()) => redirect_with_info(RedirectTarget::ModerationUsers, ApprovalSent),
        Err(ApproveError::NotFound) => {
            redirect_with_info(RedirectTarget::ModerationUsers, AlreadyVerified)
        }
        Err(ApproveError::Token(e)) => {
            error!(
                "mod_approve_user: token gen failed for user {}: {e}",
                target.id
            );
            redirect_with_error(RedirectTarget::ModerationUsers, ServerError)
        }
        Err(ApproveError::Db(e)) => {
            error!(
                "mod_approve_user: approve_pending_user failed for user {}: {e}",
                target.id
            );
            redirect_with_error(RedirectTarget::ModerationUsers, DbError)
        }
        Err(ApproveError::Email(e)) => {
            error!("mod_approve_user: send failed for user {}: {e}", target.id);
            redirect_with_error(RedirectTarget::ModerationUsers, ServerError)
        }
    }
}

pub(crate) async fn approve_and_send(
    cfg: &web::Data<SiteConfig>,
    pool: &SqlitePool,
    token_key: &str,
    target: &db::UserRow,
) -> Result<(), ApproveError> {
    let token = confirm_email::generate_token_with_expiration(
        target.email.clone(),
        token_key.to_string(),
        3600,
    )
    .map_err(|e| ApproveError::Token(e.to_string()))?;

    let Some((email, first_name)) = db::approve_pending_user(pool, target.id, &token)
        .await
        .map_err(ApproveError::Db)?
    else {
        return Err(ApproveError::NotFound);
    };

    let url = format!(
        "{}/confirm?token={}",
        cfg.base_url.trim_end_matches('/'),
        token
    );
    send_challenge_email(cfg, &email, &first_name, &url, Confirmation)
        .await
        .map_err(ApproveError::Email)?;

    Ok(())
}

pub(crate) enum ApproveError {
    Token(String),
    Db(sqlx::Error),
    Email(crate::routes::email::EmailError),
    NotFound,
}

#[derive(Deserialize)]
pub struct LoginToggleForm {
    pub user_id: i64,
    pub enabled: i64,
}

pub async fn mod_disable_login(
    actor: RequireModerator,
    form: web::Form<LoginToggleForm>,
    pool: web::Data<SqlitePool>,
    client: web::Data<Client>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let target = match db::find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_disable_login: find_by_id failed for {}: {e}",
                form.user_id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    let enabled = form.enabled != 0;
    if target.enabled == enabled {
        return redirect_with_info(
            RedirectTarget::ModerationUsers,
            if enabled {
                LoginAlreadyEnabled
            } else {
                LoginAlreadyDisabled
            },
        );
    }

    if !enabled {
        if let Err(e) = opensim_disable_account(&client, &pool, &config, form.user_id).await {
            error!(
                "mod_disable_login: OpenSim disable failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, FailedToDeleteSimAccount);
        }
    } else if let Err(e) = opensim_enable_account(&client, &pool, &config, form.user_id).await {
        error!(
            "mod_disable_login: OpenSim enable failed for user {}: {e}",
            target.id
        );
        return redirect_with_error(RedirectTarget::ModerationUsers, FailedToEnableSimAccount);
    }

    match db::set_enabled(pool.get_ref(), target.id, enabled).await {
        Ok(true) => redirect_with_info(
            RedirectTarget::ModerationUsers,
            if enabled { LoginEnabled } else { LoginDisabled },
        ),
        Ok(false) => redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_disable_login: set_enabled failed for user {}: {e}",
                target.id
            );
            redirect_with_error(RedirectTarget::ModerationUsers, DbError)
        }
    }
}

const EMAIL_DOMAIN_ROW_TPL: &str =
    include_str!("../../site/_includes/moderation/email_domain_ban_row.html");
const EMAIL_ROW_TPL: &str = include_str!("../../site/_includes/moderation/email_ban_row.html");
const JEKYLL_PLUGINS_BANS_EMAIL: &str = "moderation/email/index.html";

const PATH_EMAIL: &str = "/moderation/email";

pub async fn moderation_email(
    actor: RequireModerator,
    query: web::Query<PageQuery>,
    pool: web::Data<SqlitePool>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let page = query.page.max(1);

    let domain = match list_email_domain_bans_page(pool.get_ref(), page, PER_PAGE).await {
        Ok(result) => result,
        Err(e) => {
            error!("moderation_email: failed loading email domain bans: {e}");

            return HttpResponse::InternalServerError().body("Could not load email domain bans");
        }
    };

    let email = match list_email_bans_page(pool.get_ref(), page, PER_PAGE).await {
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
            &render_pager(page, domain.1, PER_PAGE, PATH_EMAIL),
        )
        .replace(
            "<!--EMAIL_BAN_PAGER-->",
            &render_pager(page, email.1, PER_PAGE, PATH_EMAIL),
        );

    render_page(&html, Some(&actor.0), config)
}
fn render_email_ban(ban: &EmailBanRow) -> String {
    render_email_ban_row(EMAIL_ROW_TPL, ban, "__EMAIL_ADDRESS__", "email")
}

fn render_email_domain_ban(ban: &EmailBanRow) -> String {
    render_email_ban_row(
        EMAIL_DOMAIN_ROW_TPL,
        ban,
        "__EMAIL_DOMAIN__",
        "email_domain",
    )
}

fn render_email_ban_row(
    template: &str,
    ban: &EmailBanRow,
    value_placeholder: &str,
    ban_type: &str,
) -> String {
    let value = esc(&ban.value);

    let reason = ban
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
        .map(esc)
        .unwrap_or_else(|| "No reason provided".into());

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
        action = "/moderation/email/bans/delete",
        ban_id = ban.id,
        ban_type = esc(ban_type),
    );

    template
        .replace(value_placeholder, &value)
        .replace("__BAN_ID__", &ban.id.to_string())
        .replace("__BAN_TYPE__", &esc(ban_type))
        .replace("__BAN_VALUE__", &value)
        .replace("__BAN_REASON__", &reason)
        .replace("__BAN_CREATED__", &esc(&ban.created_at))
        .replace("__BAN_EXPIRES__", &expires)
        .replace(
            "__CREATED_BY__",
            &ban.created_by
                .map(|id| id.to_string())
                .unwrap_or_else(|| "Unknown".into()),
        )
        .replace("__ACTIONS__", &actions)
}

#[derive(Debug, Deserialize)]
pub struct DeleteBanForm {
    pub ban_id: i64,
    pub ban_type: String,
}
pub async fn email_delete_ban(
    _actor: RequireModerator,
    form: web::Form<DeleteBanForm>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let result = match form.ban_type.as_str() {
        "email" => delete_email_ban(pool.get_ref(), form.ban_id).await,
        "email_domain" => delete_email_domain_ban(pool.get_ref(), form.ban_id).await,
        _ => {
            return HttpResponse::BadRequest().body("Invalid email ban type");
        }
    };

    match result {
        Ok(true) => HttpResponse::SeeOther()
            .append_header(("Location", PATH_EMAIL))
            .finish(),

        Ok(false) => HttpResponse::NotFound().body("Email ban not found"),

        Err(e) => {
            error!("email_delete_ban: failed deleting email ban: {e}");
            HttpResponse::InternalServerError().body("Could not delete email ban")
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateEmailBanForm {
    pub value: String,
    pub reason: Option<String>,
}

pub async fn email_create_ban(
    actor: RequireModerator,
    form: web::Form<CreateEmailBanForm>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let value = form.value.trim().to_lowercase();

    if value.is_empty() {
        return redirect_with_error(RedirectTarget::ModerationEmails, AppError::EmptyBanValue);
    }

    let reason = form
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty());

    let result = if value.contains('@') {
        let valid_email = value.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && !domain.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !value.chars().any(char::is_whitespace)
        });

        if !valid_email {
            return redirect_with_error(
                RedirectTarget::ModerationEmails,
                AppError::InvalidEmailFormat,
            );
        }

        create_email_ban(pool.get_ref(), &value, reason, Some(actor.0.id), None).await
    } else {
        let url_input = if value.contains("://") {
            value.clone()
        } else {
            format!("https://{value}")
        };

        let domain = match Url::parse(&url_input) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => match url.host_str() {
                Some(host) if host.contains('.') => host.trim_end_matches('.').to_lowercase(),
                _ => {
                    return redirect_with_error(
                        RedirectTarget::ModerationEmails,
                        AppError::InvalidGridUrl,
                    );
                }
            },
            _ => {
                return redirect_with_error(
                    RedirectTarget::ModerationEmails,
                    AppError::InvalidGridUrl,
                );
            }
        };

        create_email_domain_ban(pool.get_ref(), &domain, reason, Some(actor.0.id), None).await
    };

    match result {
        Ok(_) => HttpResponse::SeeOther()
            .append_header(("Location", PATH_EMAIL))
            .finish(),

        Err(e) => {
            error!("email_create_ban: failed creating email ban: {e}");
            redirect_with_error(
                RedirectTarget::ModerationEmails,
                AppError::FailedToCreateEmailban,
            )
        }
    }
}
