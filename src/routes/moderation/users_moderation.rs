use crate::{
    Permission, RedirectTarget, SignupStatus, SiteConfig,
    grid::{
        accounts::{opensim_create_account, opensim_disable_account, opensim_enable_account},
        generate_accounts::set_grid_link,
    },
    main_templates::{PER_PAGE, PageQuery},
    notices::{
        AppError::{
            BadRequest, DbError, EmailTaken, FailedToCreateSimAccount, FailedToDeleteSimAccount,
            FailedToEnableSimAccount, Forbidden, NotFound, RoleUnchanged, ServerError,
        },
        AppInfo::{
            AlreadyVerified, ApprovalSent, GridAccountCreated, LoginAlreadyDisabled,
            LoginAlreadyEnabled, LoginDisabled, LoginEnabled, ResetLinkSet, RoleUpdated,
            UserDeleted, UserMarkedForDeletion, UserRejected,
        },
        redirect_with_error, redirect_with_info,
    },
    render_page,
    routes::{
        account::account_db::{email_taken_by_other, set_pending_email},
        email::{
            ChallengeEmailType::{Confirmation, PasswordReset},
            send_challenge_email,
        },
        login::auth::RequireModerator,
        moderation::{
            users_db::{
                approve_pending_user, delete_user, force_password_reset, list_pending_for_admin,
                list_users_page, mark_user_for_deletion, set_enabled, set_role,
                update_pending_confirmation_token,
            },
            users_templates::{can_moderate, render_users_page},
        },
        routes_db::{UserRow, find_by_id, get_grid_principal_id},
    },
};
use actix_web::{HttpResponse, web};
use log::{error, info};
use reqwest::Client;
use serde::Deserialize;
use sqlx::SqlitePool;
use uuid::Uuid;

pub(crate) enum ApproveError {
    Token(String),
    Db(sqlx::Error),
    Email(crate::routes::email::EmailError),
    NotFound,
}
/// moderation page for showing users, and their email verification status
pub async fn mod_users(
    actor: RequireModerator,
    q: web::Query<PageQuery>,
    pool: web::Data<SqlitePool>,
    cfg: web::Data<SiteConfig>,
) -> HttpResponse {
    let now = chrono::Utc::now().timestamp();

    let users_page = match list_users_page(pool.get_ref(), q.page.max(1), PER_PAGE).await {
        Ok(p) => p,
        Err(e) => {
            error!("mod_users: users query failed: {e}");
            return HttpResponse::InternalServerError().body("could not load users");
        }
    };

    let show_pending = cfg.signups_allowed == SignupStatus::Request;

    let pending = if show_pending {
        match list_pending_for_admin(pool.get_ref()).await {
            Ok(p) => p,
            Err(e) => {
                error!("mod_users: pending query failed: {e}");
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    let html = match render_users_page(&users_page, &pending, show_pending, &actor.0, now) {
        Ok(html) => html,
        Err(e) => {
            error!("admin_users: {e}");
            return HttpResponse::InternalServerError().body(e);
        }
    };

    render_page(&html, Some(&actor.0), &cfg)
}

#[derive(Deserialize)]
pub struct LinkGridForm {
    pub user_id: i64,
    pub uuid: String,
}

pub async fn mod_link_grid(
    actor: RequireModerator,
    form: web::Form<LinkGridForm>,
    pool: web::Data<SqlitePool>,
    config: web::Data<SiteConfig>,
    token_key: web::Data<String>,
) -> HttpResponse {
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!("mod_link_grid: find_by_id failed for {}: {e}", form.user_id);
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    let Some(opensim_db) = config.db.as_ref() else {
        error!("mod_link_grid: No OpenSim DB configured");
        return redirect_with_error(RedirectTarget::ModerationUsers, ServerError);
    };

    let uuid = form.uuid.trim();

    match set_grid_link(
        opensim_db,
        pool.get_ref(),
        &config,
        token_key.get_ref(),
        target.id,
        uuid,
        &target.first_name,
        &target.last_name,
        &target.email,
    )
    .await
    {
        Ok(()) => redirect_with_info(RedirectTarget::ModerationUsers, ResetLinkSet),
        Err(e) if e.to_string().contains("Name mismatch") => {
            error!("mod_link_grid: {e}");
            redirect_with_error(RedirectTarget::ModerationUsers, BadRequest)
        }
        Err(e) if e.to_string().contains("UUID not found") => {
            error!("mod_link_grid: {e}");
            redirect_with_error(RedirectTarget::ModerationUsers, NotFound)
        }
        Err(e) => {
            error!("mod_link_grid: linking failed for {}: {e}", target.id);
            redirect_with_error(RedirectTarget::ModerationUsers, ServerError)
        }
    }
}

pub async fn mod_generate_grid(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    pool: web::Data<SqlitePool>,
    client: web::Data<Client>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_generate_grid: find_by_id failed for {}: {e}",
                form.user_id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    if target.grid_linked {
        return redirect_with_error(RedirectTarget::ModerationUsers, BadRequest);
    }

    let temp_password = Uuid::new_v4().to_string();

    match opensim_create_account(
        &client,
        &pool,
        &config,
        &target.first_name,
        &target.last_name,
        &temp_password,
        &target.email,
        target.id,
    )
    .await
    {
        Ok(()) => redirect_with_info(RedirectTarget::ModerationUsers, GridAccountCreated),
        Err(e) => {
            error!(
                "mod_generate_grid: create_account failed for {}: {e}",
                target.id
            );
            redirect_with_error(RedirectTarget::ModerationUsers, FailedToCreateSimAccount)
        }
    }
}

/// form for performing an operation on a single user
#[derive(Deserialize)]
pub struct TargetUserForm {
    pub user_id: i64,
}
/// Reject a pending signup request: unconditionally remove the row.
/// Only valid for unapproved requests; approved accounts must go through
/// `mod_delete_user` so their grid linkage is handled.
pub async fn mod_reject_user(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_reject_user: find_by_id failed for {}: {e}",
                form.user_id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    match delete_user(pool.get_ref(), target.id).await {
        Ok(true) => redirect_with_info(RedirectTarget::ModerationUsers, UserRejected),
        Ok(false) => redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!("mod_reject_user: delete_user failed for {}: {e}", target.id);
            redirect_with_error(RedirectTarget::ModerationUsers, DbError)
        }
    }
}

/// mark user for deletion
/// this doesn't actually delete the user unless the user has not been linked to a hypergrid account.
/// this simply disables login and adds a field in the db to remove them
pub async fn mod_delete_user(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    pool: web::Data<SqlitePool>,
    client: web::Data<Client>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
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
        Ok(pid) => pid,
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

        match mark_user_for_deletion(pool.get_ref(), target.id).await {
            Ok(true) => {
                info!(
                    "mod_delete_user: user {} marked for deletion; OpenSim login disabled",
                    target.id
                );
                redirect_with_info(RedirectTarget::ModerationUsers, UserMarkedForDeletion)
            }
            Ok(false) => {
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
        match delete_user(pool.get_ref(), target.id).await {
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

/// trigger a password reset for the user from the mod interface
pub async fn mod_reset_password(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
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

    let email = match force_password_reset(pool.get_ref(), target.id, &token).await {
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

/// set user role from the mod interface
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

    let target = match find_by_id(pool.get_ref(), form.user_id).await {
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

    match set_role(pool.get_ref(), target.id, form.role).await {
        Ok(true) => redirect_with_info(RedirectTarget::ModerationUsers, RoleUpdated),
        Ok(false) => redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!("mod_set_role: set_role failed for user {}: {e}", target.id);
            redirect_with_error(RedirectTarget::ModerationUsers, DbError)
        }
    }
}

/// approve a pending user's access request
pub async fn mod_approve_user(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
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

/// approve a pending request, and send them a challenge email
pub async fn approve_and_send(
    cfg: &web::Data<SiteConfig>,
    pool: &SqlitePool,
    token_key: &str,
    target: &UserRow,
) -> Result<(), ApproveError> {
    let token = confirm_email::generate_token_with_expiration(
        target.email.clone(),
        token_key.to_string(),
        3600,
    )
    .map_err(|e| ApproveError::Token(e.to_string()))?;

    let Some((email, first_name)) = approve_pending_user(pool, target.id, &token)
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

#[derive(Deserialize)]
pub struct ModEmailForm {
    pub user_id: i64,
    pub email: String,
}

pub async fn mod_change_email(
    actor: RequireModerator,
    form: web::Form<ModEmailForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::ModerationUsers, NotFound),
        Err(e) => {
            error!(
                "mod_change_email: find_by_id failed for {}: {e}",
                form.user_id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    };

    if !can_moderate(&actor.0, target.role, target.id) {
        return redirect_with_error(RedirectTarget::ModerationUsers, Forbidden);
    }

    let new_email = form.email.trim();

    if new_email.is_empty() || !new_email.contains('@') {
        return redirect_with_error(RedirectTarget::ModerationUsers, BadRequest);
    }

    if new_email.eq_ignore_ascii_case(&target.email) {
        return redirect_with_error(RedirectTarget::ModerationUsers, BadRequest);
    }

    match email_taken_by_other(pool.get_ref(), new_email, target.id).await {
        Ok(true) => return redirect_with_error(RedirectTarget::ModerationUsers, EmailTaken),
        Ok(false) => {}
        Err(e) => {
            error!(
                "mod_change_email: email_taken_by_other failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    }

    let token = match confirm_email::generate_token_with_expiration(
        new_email.to_string(),
        token_key.get_ref().clone(),
        3600,
    ) {
        Ok(t) => t,
        Err(e) => {
            error!(
                "mod_change_email: token generation failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, ServerError);
        }
    };

    match set_pending_email(pool.get_ref(), target.id, new_email, &token).await {
        Ok(true) => {}
        Ok(false) => {
            error!(
                "mod_change_email: set_pending_email affected 0 rows for user {}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
        Err(e) => {
            error!(
                "mod_change_email: set_pending_email failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    }

    // Send email
    let url = format!(
        "{}/confirm_email_change?token={}",
        cfg.base_url.trim_end_matches('/'),
        token
    );
    if let Err(e) =
        send_challenge_email(&cfg, new_email, &target.first_name, &url, PasswordReset).await
    {
        error!("mod_change_email: send failed for user {}: {e}", target.id);
        return redirect_with_error(RedirectTarget::ModerationUsers, ServerError);
    }

    redirect_with_info(RedirectTarget::ModerationUsers, ResetLinkSet)
}

/// Enable or disable user login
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
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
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

    match set_enabled(pool.get_ref(), target.id, enabled).await {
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

/// Resend the confirmation email for an already-approved account.
pub async fn mod_resend_confirmation(
    actor: RequireModerator,
    form: web::Form<TargetUserForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let target = match find_by_id(pool.get_ref(), form.user_id).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return redirect_with_error(RedirectTarget::ModerationUsers, NotFound);
        }
        Err(e) => {
            error!(
                "mod_resend_confirmation: find_by_id failed for {}: {e}",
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
        Ok(token) => token,
        Err(e) => {
            error!(
                "mod_resend_confirmation: token generation failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, ServerError);
        }
    };

    match update_pending_confirmation_token(pool.get_ref(), target.id, &token).await {
        Ok(true) => {}
        Ok(false) => {
            return redirect_with_info(RedirectTarget::ModerationUsers, AlreadyVerified);
        }
        Err(e) => {
            error!(
                "mod_resend_confirmation: token update failed for user {}: {e}",
                target.id
            );
            return redirect_with_error(RedirectTarget::ModerationUsers, DbError);
        }
    }

    let url = format!(
        "{}/confirm?token={}",
        cfg.base_url.trim_end_matches('/'),
        token
    );

    if let Err(e) =
        send_challenge_email(&cfg, &target.email, &target.first_name, &url, Confirmation).await
    {
        error!(
            "mod_resend_confirmation: email send failed for user {}: {e}",
            target.id
        );
        return redirect_with_error(RedirectTarget::ModerationUsers, ServerError);
    }

    redirect_with_info(RedirectTarget::ModerationUsers, ApprovalSent)
}
