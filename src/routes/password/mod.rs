mod password_db;

use actix_session::Session;
use actix_web::{
    HttpResponse,
    web::{self, Form},
};
use confirm_email::generate_token_with_expiration;
use reqwest::Client;
use serde::Deserialize;
use sqlx::SqlitePool;
use thiserror::Error;

use crate::{
    Permission, RedirectTarget, SiteConfig, UserSession,
    grid::accounts::opensim_create_account,
    notices::{
        AppError::{
            DbError, FailedToCreateSimAccount, InvalidOrExpiredToken, NoAccount,
            PasswordResetFailed, PasswordTooShort, PasswordsDontMatch, ServerError, SessionError,
        },
        AppInfo::{PasswordUpdated, ResetLinkSet},
        redirect_with_error, redirect_with_info,
    },
    routes::{
        email::{ChallengeEmailType, EmailError, send_challenge_email},
        login::auth::{TokenError, hash_password, resolve_token},
        password::password_db::{
            set_verification_token, set_verification_token_any, verify_user_and_set_password,
        },
        routes_db::{UserRow, find_by_email},
    },
};

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/confirm", web::get().to(confirm))
        .route("/set_password", web::post().to(set_password))
        .route("/reset_password", web::post().to(reset_password));
}

#[derive(Debug, Error)]
pub(crate) enum IssueTokenError {
    #[error("token generation failed: {0}")]
    Token(String),
    #[error("token write returned false")]
    TokenWrite,
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Email(#[from] EmailError),
}

// issue and send challenge token
pub(crate) async fn issue_and_send_token(
    cfg: &SiteConfig,
    pool: &SqlitePool,
    user: &UserRow,
    token_key: &str,
    url_path: &str,
    allow_verified: bool,
    email_type: ChallengeEmailType,
) -> Result<(), IssueTokenError> {
    let token = generate_token_with_expiration(user.email.clone(), token_key.to_string(), 3600)
        .map_err(|e| IssueTokenError::Token(e.to_string()))?;

    let ok = if allow_verified {
        set_verification_token_any(pool, user.id, &token).await?
    } else {
        set_verification_token(pool, user.id, &token).await?
    };
    if !ok {
        return Err(IssueTokenError::TokenWrite);
    }

    let url = format!(
        "{}{}?token={}",
        cfg.base_url.trim_end_matches('/'),
        url_path,
        token
    );
    send_challenge_email(cfg, &user.email, &user.first_name, &url, email_type).await?;
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct SetPasswordForm {
    pub token: String,
    pub password: String,
    pub password_confirm: String,
}
fn retry_url(token: &str) -> RedirectTarget {
    RedirectTarget::dynamic("/set_password", Some(("token", token)))
}

pub(crate) async fn set_password(
    config: web::Data<SiteConfig>,
    client: web::Data<Client>,
    form: Form<SetPasswordForm>,
    session: Session,
    pool: web::Data<SqlitePool>,
    token_key: web::Data<String>,
) -> HttpResponse {
    let retry = retry_url(&form.token);

    if form.password.len() < 8 {
        return redirect_with_error(retry, PasswordTooShort);
    }
    if form.password != form.password_confirm {
        return redirect_with_error(retry, PasswordsDontMatch);
    }

    let user = match resolve_token(pool.get_ref(), &form.token, token_key.get_ref().clone()).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            log::warn!("set_password: token valid but no row matches");
            return redirect_with_error(RedirectTarget::Signup, InvalidOrExpiredToken);
        }
        Err(TokenError::Invalid) => {
            return redirect_with_error(RedirectTarget::Signup, InvalidOrExpiredToken);
        }
        Err(TokenError::Db(e)) => {
            log::error!("set_password: token DB lookup failed: {e}");
            return redirect_with_error(RedirectTarget::Signup, DbError);
        }
    };

    let password_hash = match hash_password(&form.password) {
        Ok(h) => h,
        Err(e) => {
            log::error!(
                "set_password: hash_password failed for user {}: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::Signup, ServerError);
        }
    };

    match verify_user_and_set_password(pool.get_ref(), user.id, &password_hash).await {
        Ok(true) => {}
        Ok(false) => {
            log::warn!("set_password: user {} disappeared during update", user.id);
            return redirect_with_error(RedirectTarget::Signup, InvalidOrExpiredToken);
        }
        Err(e) => {
            log::error!(
                "set_password: verify_user_and_set_password failed for user {}: {e}",
                user.id
            );
            return redirect_with_error(RedirectTarget::Signup, DbError);
        }
    }

    let session_user = UserSession {
        id: user.id,
        first_name: user.first_name.clone(),
        last_name: user.last_name.clone(),
        logged_in: true,
        verified: true,
        permissions: Permission::from_db(user.role),
    };
    if let Err(e) = session.insert("user", &session_user) {
        log::error!(
            "set_password: session insert failed for user {}: {e}",
            user.id
        );
        return redirect_with_error(RedirectTarget::Login, SessionError);
    }

    match opensim_create_account(
        &client,
        &pool,
        &config,
        &user.first_name,
        &user.last_name,
        &form.password,
        &user.email,
        user.id,
    )
    .await
    {
        Ok(()) => redirect_with_info(RedirectTarget::Home, PasswordUpdated),
        Err(e) => {
            log::error!(
                "set_password: OpenSim account creation failed for user {}: {e}",
                user.id
            );
            redirect_with_error(RedirectTarget::Home, FailedToCreateSimAccount)
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ConfirmQuery {
    pub token: String,
}
/// this handles swapping between resetting and setting passwords
pub(crate) async fn confirm(
    query: web::Query<ConfirmQuery>,
    pool: web::Data<SqlitePool>,
    token_key: web::Data<String>,
) -> HttpResponse {
    let user = match resolve_token(pool.get_ref(), &query.token, token_key.get_ref().clone()).await
    {
        Ok(Some(u)) => u,
        Ok(None) => {
            log::warn!("confirm: token valid but no row matches");
            return redirect_with_error(RedirectTarget::Signup, InvalidOrExpiredToken);
        }
        Err(TokenError::Invalid) => {
            return redirect_with_error(RedirectTarget::Signup, InvalidOrExpiredToken);
        }
        Err(TokenError::Db(e)) => {
            log::error!("confirm: token DB lookup failed: {e}");
            return redirect_with_error(RedirectTarget::Signup, DbError);
        }
    };

    let destination = if user.is_verified() {
        RedirectTarget::dynamic("/reset_password", Some(("token", &query.token)))
    } else {
        RedirectTarget::dynamic("/set_password", Some(("token", &query.token)))
    };

    HttpResponse::SeeOther()
        .insert_header(("Location", destination.path().into_owned()))
        .finish()
}

#[derive(Deserialize)]
pub(crate) struct ResetPasswordForm {
    pub email: String,
}
pub(crate) async fn reset_password(
    cfg: web::Data<SiteConfig>,
    form: web::Form<ResetPasswordForm>,
    pool: web::Data<SqlitePool>,
    token_key: web::Data<String>,
) -> HttpResponse {
    let email = form.email.trim();

    let target = match find_by_email(pool.get_ref(), email).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            log::info!("reset_password: no account for email {email}");
            return redirect_with_error(RedirectTarget::ForgotPassword, NoAccount);
        }
        Err(e) => {
            log::error!("reset_password: find_by_email failed for {email}: {e}");
            return redirect_with_error(RedirectTarget::ForgotPassword, DbError);
        }
    };

    match issue_and_send_token(
        &cfg,
        pool.get_ref(),
        &target,
        token_key.get_ref(),
        "/confirm",
        true,
        ChallengeEmailType::PasswordReset,
    )
    .await
    {
        Ok(()) => redirect_with_info(RedirectTarget::ForgotPassword, ResetLinkSet),
        Err(e) => {
            log::error!(
                "reset_password: issue_and_send_token failed for user {}: {e}",
                target.id
            );
            redirect_with_error(RedirectTarget::ForgotPassword, PasswordResetFailed)
        }
    }
}
