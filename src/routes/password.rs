use actix_session::Session;
use actix_web::{
    HttpResponse,
    web::{self, Form},
};
use confirm_email::generate_token_with_expiration;
use reqwest::Client;
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::{
    Permission, SiteConfig, UserSession, db,
    grid::accounts::opensim_create_account,
    routes::{
        auth::{self, TokenError, hash_password},
        email::{ChallengeEmailType, send_challenge_email},
        errors::{
            AppError::{
                DbError, FailedToCreateSimAccount, InvalidOrExpiredToken, PasswordTooShort,
                PasswordsDontMatch, ServerError, SessionError,
            },
            redirect_with_error,
        },
        info::{AppInfo::PasswordUpdated, redirect_with_info},
    },
};

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/confirm", web::get().to(confirm))
        .route("/set_password", web::post().to(set_password));
}

// issue and send challenge token
pub(crate) async fn issue_and_send_token(
    cfg: &web::Data<SiteConfig>,
    pool: &SqlitePool,
    user: &db::UserRow,
    token_key: &str,
    url_path: &str,
    allow_verified: bool,
    email_type: ChallengeEmailType,
) -> Result<(), Box<dyn std::error::Error>> {
    let token = generate_token_with_expiration(user.email.clone(), token_key.to_string(), 3600)?;

    let ok = if allow_verified {
        db::set_verification_token_any(pool, user.id, &token).await?
    } else {
        db::set_verification_token(pool, user.id, &token).await?
    };
    if !ok {
        return Err("token write returned false".into());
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

// post data coming from web for setting the password for an unverifired user
#[derive(Deserialize)]
pub(crate) struct SetPasswordForm {
    pub token: String,
    pub password: String,
    pub password_confirm: String,
}
pub(crate) async fn set_password(
    config: web::Data<SiteConfig>,
    client: web::Data<Client>,
    form: Form<SetPasswordForm>,
    session: Session,
    pool: web::Data<SqlitePool>,
    token_key: web::Data<String>,
) -> HttpResponse {
    let retry_url = format!("/set_password?token={}", form.token);

    if form.password.len() < 8 {
        return redirect_with_error(&retry_url, PasswordTooShort, None);
    }
    if form.password != form.password_confirm {
        return redirect_with_error(&retry_url, PasswordsDontMatch, None);
    }

    let user =
        match auth::resolve_token(pool.get_ref(), &form.token, token_key.get_ref().clone()).await {
            Ok(Some(u)) => u,
            Ok(None) => {
                log::warn!("set_password: token valid but no row matches");
                return redirect_with_error("/signup", InvalidOrExpiredToken, None);
            }
            Err(TokenError::Invalid(_)) => {
                return redirect_with_error("/signup", InvalidOrExpiredToken, None);
            }
            Err(TokenError::Db(e)) => return redirect_with_error("/signup", DbError, Some(&e)),
        };

    let password_hash = match hash_password(&form.password) {
        Ok(h) => h,
        Err(e) => return redirect_with_error("/signup", ServerError, Some(&e)),
    };

    match db::verify_user_and_set_password(pool.get_ref(), user.id, &password_hash).await {
        Ok(true) => {}
        Ok(false) => {
            log::warn!("set_password: user {} disappeared during update", user.id);
            return redirect_with_error("/signup", InvalidOrExpiredToken, None);
        }
        Err(e) => return redirect_with_error("/signup", DbError, Some(&e)),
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
        return redirect_with_error("/login", SessionError, Some(&e));
    }

    match opensim_create_account(
        &client,
        &pool,
        &config,
        &user.first_name,
        &user.last_name,
        &form.password.clone(),
        &user.email,
        user.id,
    )
    .await
    {
        Ok(()) => redirect_with_info("/", PasswordUpdated),
        Err(e) => {
            log::error!(
                "set_password: OpenSim account creation failed for user {}: {}",
                user.id,
                e
            );
            redirect_with_error("/", FailedToCreateSimAccount, None)
        }
    }
}

/// post data for confirming a password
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
    let user = match auth::resolve_token(pool.get_ref(), &query.token, token_key.get_ref().clone())
        .await
    {
        Ok(Some(u)) => u,
        Ok(None) => {
            log::warn!("confirm: token valid but no row matches");
            return redirect_with_error("/signup", InvalidOrExpiredToken, None);
        }
        Err(TokenError::Invalid(_)) => {
            return redirect_with_error("/signup", InvalidOrExpiredToken, None);
        }
        Err(TokenError::Db(e)) => return redirect_with_error("/signup", DbError, Some(&e)),
    };

    let destination = if user.is_verified() {
        format!("/reset_password?token={}", query.token)
    } else {
        format!("/set_password?token={}", query.token)
    };

    HttpResponse::SeeOther()
        .insert_header(("Location", destination))
        .finish()
}
