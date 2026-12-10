use actix_session::Session;
use actix_web::{
    HttpResponse,
    web::{self, Form},
};
use log::{error, info};
use reqwest::Client;
use serde::Deserialize;
use sqlx::SqlitePool;
use validator_rs::is_valid_email;

use crate::{
    RedirectTarget, SiteConfig, UserSession,
    db::{self, get_grid_principal_id},
    grid::accounts::{opensim_delete_account, opensim_set_password, opensim_update_email},
    notices::{
        AppError::{
            DbError, EmailTaken, EmailsDontMatch, FailedToDeleteSimAccount,
            FailedToUpdateSimPassword, GridNotLinked, InvalidCredentials, InvalidEmailFormat,
            InvalidOrExpiredToken, MissingCredentials, PasswordTooShort, PasswordsDontMatch,
            ServerError, TokenGenerationFailed,
        },
        AppInfo::{CheckEmail, EmailUpdated, PasswordUpdated},
        redirect_with_error, redirect_with_info,
    },
    routes::{
        auth::{self, TokenError, hash_password, verify_password},
        email::{ChallengeEmailType::PasswordReset, send_challenge_email},
    },
};

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/change_email", web::post().to(change_email))
        .route("/confirm_email_change", web::get().to(confirm_email_change))
        .route("/change_password", web::post().to(change_password))
        .route("/delete_account", web::post().to(delete_account));
}

fn viewer(session: &Session) -> Option<UserSession> {
    session
        .get::<UserSession>("user")
        .ok()
        .flatten()
        .filter(|u| u.logged_in && u.verified)
}

async fn authenticate(
    pool: &SqlitePool,
    session: &Session,
    password: &str,
) -> Result<Option<db::UserRow>, sqlx::Error> {
    let Some(current) = viewer(session) else {
        return Ok(None);
    };

    let user = match db::find_by_username(pool, &current.first_name, &current.last_name).await? {
        Some(u) => u,
        None => return Ok(None),
    };

    let Some(hash) = user.password_hash.as_deref() else {
        return Ok(None);
    };

    if !verify_password(password, hash) {
        return Ok(None);
    }

    Ok(Some(user))
}

#[derive(Deserialize)]
pub(crate) struct NameForm {
    pub first_name: String,
    pub last_name: String,
    pub password: String,
}

#[derive(Deserialize)]
pub(crate) struct EmailForm {
    pub email_1: String,
    pub email_2: String,
    pub password: String,
}

pub(crate) async fn change_email(
    form: Form<EmailForm>,
    session: Session,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let email_1 = form.email_1.trim();
    let email_2 = form.email_2.trim();

    if email_1.is_empty() || email_2.is_empty() || form.password.is_empty() {
        return redirect_with_error(RedirectTarget::AccountEmail, MissingCredentials);
    }

    if !email_1.eq_ignore_ascii_case(email_2) {
        return redirect_with_error(RedirectTarget::AccountEmail, EmailsDontMatch);
    }

    if !is_valid_email(email_1) {
        return redirect_with_error(RedirectTarget::AccountEmail, InvalidEmailFormat);
    }

    let new_email = email_1;

    let user = match authenticate(pool.get_ref(), &session, &form.password).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::AccountEmail, InvalidCredentials),
        Err(e) => {
            error!("change_email: auth lookup failed: {e}");
            return redirect_with_error(RedirectTarget::AccountEmail, DbError);
        }
    };

    if new_email.eq_ignore_ascii_case(&user.email) {
        return redirect_with_info(RedirectTarget::AccountEmail, CheckEmail);
    }

    match db::email_taken_by_other(pool.get_ref(), new_email, user.id).await {
        Ok(true) => return redirect_with_error(RedirectTarget::AccountEmail, EmailTaken),
        Ok(false) => {}
        Err(e) => {
            error!(
                "change_email: email_taken_by_other failed for user {}: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountEmail, DbError);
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
                "change_email: token generation failed for user {}: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountEmail, TokenGenerationFailed);
        }
    };

    match db::set_pending_email(pool.get_ref(), user.id, new_email, &token).await {
        Ok(true) => {}
        Ok(false) => {
            error!(
                "change_email: set_pending_email affected 0 rows for user {}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountEmail, DbError);
        }
        Err(e) => {
            error!(
                "change_email: set_pending_email failed for user {}: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountEmail, DbError);
        }
    }

    let url = format!(
        "{}/confirm_email_change?token={}",
        cfg.base_url.trim_end_matches('/'),
        token
    );
    if let Err(e) =
        send_challenge_email(&cfg, new_email, &user.first_name, &url, PasswordReset).await
    {
        error!("change_email: send failed for user {}: {e}", user.id);
        return redirect_with_error(RedirectTarget::AccountEmail, ServerError);
    }

    redirect_with_info(RedirectTarget::AccountEmail, CheckEmail)
}

#[derive(Deserialize)]
pub(crate) struct PasswordForm {
    pub password_1: String,
    pub password_2: String,
    pub password: String,
}
pub(crate) async fn change_password(
    form: Form<PasswordForm>,
    session: Session,
    config: web::Data<SiteConfig>,
    pool: web::Data<SqlitePool>,
    client: web::Data<Client>,
) -> HttpResponse {
    if form.password.is_empty() || form.password_1.is_empty() || form.password_2.is_empty() {
        return redirect_with_error(RedirectTarget::AccountPassword, MissingCredentials);
    }

    if form.password_1.len() < 8 {
        return redirect_with_error(RedirectTarget::AccountPassword, PasswordTooShort);
    }

    if form.password_1 != form.password_2 {
        return redirect_with_error(RedirectTarget::AccountPassword, PasswordsDontMatch);
    }

    let user = match authenticate(pool.get_ref(), &session, &form.password).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return redirect_with_error(RedirectTarget::AccountPassword, InvalidCredentials);
        }
        Err(e) => {
            error!("change_password: auth lookup failed: {e}");
            return redirect_with_error(RedirectTarget::AccountPassword, DbError);
        }
    };

    let new_hash = match hash_password(&form.password_1) {
        Ok(h) => h,
        Err(e) => {
            error!(
                "change_password: hash_password failed for user {}: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountPassword, ServerError);
        }
    };

    match db::update_password(pool.get_ref(), user.id, &new_hash).await {
        Ok(true) => {}
        Ok(false) => {
            error!(
                "change_password: update_password affected 0 rows for user {}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountPassword, DbError);
        }
        Err(e) => {
            error!(
                "change_password: update_password failed for user {}: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountPassword, DbError);
        }
    }

    let principal_id = match get_grid_principal_id(pool.get_ref(), user.id).await {
        Ok(Some(pid)) => pid,
        Ok(None) => {
            error!("change_password: user {} has no grid link", user.id);
            return redirect_with_error(RedirectTarget::Account, GridNotLinked);
        }
        Err(e) => {
            error!(
                "change_password: fetching grid id failed for user {}: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::Account, DbError);
        }
    };

    match opensim_set_password(&client, &config, &principal_id, &form.password).await {
        Ok(()) => redirect_with_info(RedirectTarget::Account, PasswordUpdated),
        Err(e) => {
            error!(
                "change_password: ROBUST password sync failed for user {} ({}): {e}",
                user.id, principal_id
            );
            redirect_with_error(RedirectTarget::Account, FailedToUpdateSimPassword)
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct EmailConfirmQuery {
    pub token: String,
}
pub(crate) async fn confirm_email_change(
    query: web::Query<EmailConfirmQuery>,
    pool: web::Data<SqlitePool>,
    token_key: web::Data<String>,
    client: web::Data<Client>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let user = match auth::resolve_token(pool.get_ref(), &query.token, token_key.get_ref().clone())
        .await
    {
        Ok(Some(u)) => u,
        Ok(None) => {
            return redirect_with_error(RedirectTarget::AccountEmail, InvalidOrExpiredToken);
        }
        Err(TokenError::Invalid(_)) => {
            return redirect_with_error(RedirectTarget::AccountEmail, InvalidOrExpiredToken);
        }
        Err(TokenError::Db(e)) => {
            error!("confirm_email_change: token DB lookup failed: {e}");
            return redirect_with_error(RedirectTarget::AccountEmail, DbError);
        }
    };

    match db::commit_email_change(pool.get_ref(), user.id).await {
        Ok(Some(new_email)) => {
            if let Err(e) = opensim_update_email(&client, &pool, &config, user.id, &new_email).await
            {
                error!(
                    "confirm_email_change: OpenSim email update failed for user {}: {e}",
                    user.id
                );
                return redirect_with_error(RedirectTarget::AccountEmail, ServerError);
            }

            info!("confirm_email_change: user {} now {new_email}", user.id);
            redirect_with_info(RedirectTarget::Account, EmailUpdated)
        }
        Ok(None) => redirect_with_error(RedirectTarget::AccountEmail, InvalidOrExpiredToken),
        Err(e) => {
            error!(
                "confirm_email_change: commit_email_change failed for user {}: {e}",
                user.id
            );
            redirect_with_error(RedirectTarget::AccountEmail, DbError)
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct DeleteForm {
    pub password: String,
}
pub(crate) async fn delete_account(
    form: Form<DeleteForm>,
    session: Session,
    pool: web::Data<SqlitePool>,
    client: web::Data<Client>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    if form.password.is_empty() {
        return redirect_with_error(RedirectTarget::AccountDelete, MissingCredentials);
    }

    let user = match authenticate(pool.get_ref(), &session, &form.password).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::AccountDelete, InvalidCredentials),
        Err(e) => {
            error!("delete_account: auth lookup failed: {e}");
            return redirect_with_error(RedirectTarget::AccountDelete, DbError);
        }
    };

    if let Err(e) = opensim_delete_account(&client, &pool, &config, user.id).await {
        error!(
            "delete_account: OpenSim account deletion failed for user {}: {e}",
            user.id
        );
        return redirect_with_error(RedirectTarget::AccountDelete, FailedToDeleteSimAccount);
    }

    match sqlx::query(
        "UPDATE users
         SET enabled = 0,
             mark_for_deletion = unixepoch()
         WHERE id = ?",
    )
    .bind(user.id)
    .execute(pool.get_ref())
    .await
    {
        Ok(result) if result.rows_affected() == 1 => {
            info!(
                "delete_account: user {} marked for deletion; website and OpenSim logins disabled",
                user.id
            );
        }
        Ok(_) => {
            error!(
                "delete_account: UPDATE affected != 1 rows for user {}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountDelete, DbError);
        }
        Err(e) => {
            error!(
                "delete_account: marking user {} for deletion failed: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::AccountDelete, DbError);
        }
    }

    session.purge();

    HttpResponse::SeeOther()
        .insert_header(("Location", RedirectTarget::Home.path().into_owned()))
        .finish()
}
