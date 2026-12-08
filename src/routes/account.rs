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
    SiteConfig, UserSession,
    db::{self, get_grid_principal_id},
    grid::accounts::{
        opensim_delete_account, opensim_set_password, opensim_update_email, opensim_update_name,
    },
    routes::{
        auth::{self, TokenError, hash_password, verify_password},
        email::{ChallengeEmailType::PasswordReset, send_challenge_email},
        errors::{
            AppError::{
                DbError, EmailTaken, EmailsDontMatch, FailedToDeleteSimAccount,
                FailedToUpdateSimPassword, GridNotLinked, InvalidCredentials, InvalidEmailFormat,
                InvalidOrExpiredToken, MissingCredentials, PasswordTooShort, PasswordsDontMatch,
                ServerError, SessionError, TokenGenerationFailed, UsernameTaken,
            },
            redirect_with_error,
        },
        info::{
            AppInfo::{CheckEmail, EmailUpdated, NameUpdated, PasswordUpdated},
            redirect_with_info,
        },
    },
};

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/change_email", web::post().to(change_email))
        .route("/confirm_email_change", web::get().to(confirm_email_change))
        .route("/change_name", web::post().to(change_name))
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

pub(crate) async fn change_name(
    form: Form<NameForm>,
    session: Session,
    pool: web::Data<SqlitePool>,
    client: web::Data<Client>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let first_name = form.first_name.trim();
    let last_name = form.last_name.trim();

    if first_name.is_empty() || last_name.is_empty() || form.password.is_empty() {
        return redirect_with_error("/account/name", MissingCredentials, None);
    }

    let user = match authenticate(pool.get_ref(), &session, &form.password).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error("/account/name", InvalidCredentials, None),
        Err(e) => return redirect_with_error("/account/name", DbError, Some(&e)),
    };

    if first_name.eq_ignore_ascii_case(&user.first_name)
        && last_name.eq_ignore_ascii_case(&user.last_name)
    {
        return redirect_with_info("/account", NameUpdated);
    }

    match db::name_taken_by_other(pool.get_ref(), first_name, last_name, user.id).await {
        Ok(true) => return redirect_with_error("/account/name", UsernameTaken, None),
        Ok(false) => {}
        Err(e) => return redirect_with_error("/account/name", DbError, Some(&e)),
    }

    match db::update_name(pool.get_ref(), user.id, first_name, last_name).await {
        Ok(true) => {}
        Ok(false) => return redirect_with_error("/account/name", DbError, None),
        Err(e) => return redirect_with_error("/account/name", DbError, Some(&e)),
    }

    let updated = UserSession {
        first_name: first_name.to_string(),
        last_name: last_name.to_string(),
        ..viewer(&session).unwrap()
    };
    if let Err(e) = session.insert("user", &updated) {
        return redirect_with_error("/login", SessionError, Some(&e));
    }
    if let Err(e) =
        opensim_update_name(&client, &pool, &config, user.id, first_name, last_name).await
    {
        error!(
            "Failed to update OpenSimulator account name for website user {}: {}",
            user.id, e
        );
        return redirect_with_error("/account/name", ServerError, None);
    }

    redirect_with_info("/account", NameUpdated)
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
        return redirect_with_error("/account/email", MissingCredentials, None);
    }

    if !email_1.eq_ignore_ascii_case(email_2) {
        return redirect_with_error("/account/email", EmailsDontMatch, None);
    }

    if !is_valid_email(email_1) {
        return redirect_with_error("/account/email", InvalidEmailFormat, None);
    }

    let new_email = email_1;

    let user = match authenticate(pool.get_ref(), &session, &form.password).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error("/account/email", InvalidCredentials, None),
        Err(e) => return redirect_with_error("/account/email", DbError, Some(&e)),
    };

    if new_email.eq_ignore_ascii_case(&user.email) {
        return redirect_with_info("/account/email", CheckEmail);
    }

    match db::email_taken_by_other(pool.get_ref(), new_email, user.id).await {
        Ok(true) => return redirect_with_error("/account/email", EmailTaken, None),
        Ok(false) => {}
        Err(e) => return redirect_with_error("/account/email", DbError, Some(&e)),
    }

    let token = match confirm_email::generate_token_with_expiration(
        new_email.to_string(),
        token_key.get_ref().clone(),
        3600,
    ) {
        Ok(t) => t,
        Err(e) => return redirect_with_error("/account/email", TokenGenerationFailed, Some(&e)),
    };

    match db::set_pending_email(pool.get_ref(), user.id, new_email, &token).await {
        Ok(true) => {}
        Ok(false) => return redirect_with_error("/account/email", DbError, None),
        Err(e) => return redirect_with_error("/account/email", DbError, Some(&e)),
    }

    let url = format!(
        "{}/confirm_email_change?token={}",
        cfg.base_url.trim_end_matches('/'),
        token
    );
    if let Err(e) =
        send_challenge_email(&cfg, new_email, &user.first_name, &url, PasswordReset).await
    {
        log::error!("change_email: send failed: {e}, user_id={}", user.id);
        return redirect_with_error("/account/email", ServerError, Some(&*e));
    }

    redirect_with_info("/account/email", CheckEmail)
}

#[derive(Deserialize)]
pub(crate) struct PasswordForm {
    pub password_1: String,
    pub password_2: String,
    pub password: String,
}
pub(crate) async fn change_password(
    form: Form<PasswordForm>,
    session: web::Data<Session>,
    config: web::Data<SiteConfig>,
    pool: web::Data<SqlitePool>,
    client: web::Data<Client>,
) -> HttpResponse {
    if form.password.is_empty() || form.password_1.is_empty() || form.password_2.is_empty() {
        return redirect_with_error("/account/password", MissingCredentials, None);
    }

    if form.password_1.len() < 8 {
        return redirect_with_error("/account/password", PasswordTooShort, None);
    }

    if form.password_1 != form.password_2 {
        return redirect_with_error("/account/password", PasswordsDontMatch, None);
    }

    let user = match authenticate(pool.get_ref(), &session, &form.password).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error("/account/password", InvalidCredentials, None),
        Err(e) => return redirect_with_error("/account/password", DbError, Some(&e)),
    };

    let new_hash = match hash_password(&form.password_1) {
        Ok(h) => h,
        Err(e) => return redirect_with_error("/account/password", ServerError, Some(&e)),
    };

    match db::update_password(pool.get_ref(), user.id, &new_hash).await {
        Ok(true) => {}
        Ok(false) => return redirect_with_error("/account/password", DbError, None),
        Err(e) => return redirect_with_error("/account/password", DbError, Some(&e)),
    }

    let principal_id = match get_grid_principal_id(pool.get_ref(), user.id).await {
        Ok(Some(pid)) => pid,
        Ok(None) => {
            log::warn!("set_password: user {} has no grid link", user.id);
            return redirect_with_error("/account", GridNotLinked, None);
        }
        Err(e) => {
            log::error!(
                "set_password: DB error fetching grid id for {}: {}",
                user.id,
                e
            );
            return redirect_with_error("/account", DbError, Some(&e));
        }
    };

    match opensim_set_password(&client, &config, &principal_id, &form.password).await {
        Ok(()) => redirect_with_info("/account", PasswordUpdated),
        Err(e) => {
            log::error!(
                "set_password: ROBUST password sync failed for user {} ({}): {}",
                user.id,
                principal_id,
                e
            );
            redirect_with_error("/account", FailedToUpdateSimPassword, None)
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
            return redirect_with_error("/account/email", InvalidOrExpiredToken, None);
        }
        Err(TokenError::Invalid(_)) => {
            return redirect_with_error("/account/email", InvalidOrExpiredToken, None);
        }
        Err(TokenError::Db(e)) => {
            return redirect_with_error("/account/email", DbError, Some(&e));
        }
    };

    match db::commit_email_change(pool.get_ref(), user.id).await {
        Ok(Some(new_email)) => {
            if let Err(e) = opensim_update_email(&client, &pool, &config, user.id, &new_email).await
            {
                error!(
                    "Failed to update OpenSimulator account email for website user {}: {}",
                    user.id, e
                );

                return redirect_with_error("/account/email", ServerError, None);
            }

            info!("change_email: user {} now {new_email}", user.id);
            redirect_with_info("/account", EmailUpdated)
        }
        Ok(None) => redirect_with_error("/account/email", InvalidOrExpiredToken, None),
        Err(e) => redirect_with_error("/account/email", DbError, Some(&e)),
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
        return redirect_with_error("/account/delete", MissingCredentials, None);
    }

    let user = match authenticate(pool.get_ref(), &session, &form.password).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error("/account/delete", InvalidCredentials, None),
        Err(e) => return redirect_with_error("/account/delete", DbError, Some(&e)),
    };

    if let Err(e) = opensim_delete_account(&client, &pool, &config, user.id).await {
        error!(
            "Failed to disable OpenSimulator account for website user {}: {}",
            user.id, e
        );

        return redirect_with_error("/account/delete", FailedToDeleteSimAccount, None);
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
                "Website user {} marked for deletion; website and OpenSimulator logins disabled",
                user.id
            );
        }
        Ok(_) => {
            return redirect_with_error("/account/delete", DbError, None);
        }
        Err(e) => {
            error!(
                "Failed to mark website user {} for deletion: {}",
                user.id, e
            );

            return redirect_with_error("/account/delete", DbError, Some(&e));
        }
    }

    session.purge();

    HttpResponse::SeeOther()
        .insert_header(("Location", "/"))
        .finish()
}
