pub mod auth;
mod login_db;

use crate::{
    Permission, RedirectTarget, SiteConfig, UserSession,
    notices::{
        AppError::{
            AccountDisabled, DbError, InvalidCredentials, MissingCredentials, ServerError,
            SessionError, UserNotVerified,
        },
        redirect_with_error,
    },
    routes::{
        email::ChallengeEmailType::PasswordReset,
        login::{auth::verify_password, login_db::set_last_login},
        password::issue_and_send_token,
        routes_db::{UserRow, find_by_username},
    },
};
use actix_session::Session;
use actix_web::{
    HttpResponse,
    web::{self, Form},
};
use serde::Deserialize;
use sqlx::SqlitePool;

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/login", web::post().to(login))
        .route("/logout", web::post().to(logout));
}

#[derive(Deserialize)]
pub(crate) struct LoginForm {
    pub first_name: String,
    pub last_name: String,
    pub password: String,
}

pub(crate) async fn login(
    form: Form<LoginForm>,
    session: Session,
    pool: web::Data<SqlitePool>,
    token_key: web::Data<String>,
    cfg: web::Data<SiteConfig>,
) -> HttpResponse {
    let first_name = form.first_name.trim();
    let last_name = form.last_name.trim();
    let password = &form.password;

    if first_name.is_empty() || last_name.is_empty() || password.is_empty() {
        return redirect_with_error(RedirectTarget::Login, MissingCredentials);
    }

    let user = match find_by_username(pool.get_ref(), first_name, last_name).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error(RedirectTarget::Login, InvalidCredentials),
        Err(e) => {
            log::error!("login: find_by_username failed: {e}");
            return redirect_with_error(RedirectTarget::Login, DbError);
        }
    };

    let Some(stored_hash) = user.password_hash.as_deref() else {
        return redirect_with_error(RedirectTarget::Login, InvalidCredentials);
    };

    if !verify_password(password, stored_hash) {
        return redirect_with_error(RedirectTarget::Login, InvalidCredentials);
    }

    if !user.enabled {
        return redirect_with_error(RedirectTarget::Login, AccountDisabled);
    }

    if !user.is_verified() {
        return reissue_verification(&user, &cfg, &token_key, &pool).await;
    }

    let session_user = UserSession {
        id: user.id,
        first_name: user.first_name,
        last_name: user.last_name,
        logged_in: true,
        verified: true,
        permissions: Permission::from_db(user.role),
    };

    if let Err(e) = session.insert("user", &session_user) {
        log::error!(
            "login: session insert failed for user {}: {e}",
            session_user.id
        );
        return redirect_with_error(RedirectTarget::Login, SessionError);
    }

    if let Err(e) = set_last_login(pool.get_ref(), user.id).await {
        // Non-fatal: the user is logged in, we just missed the audit timestamp.
        log::error!("login: set_last_login failed: {e}, user_id={}", user.id);
    }

    HttpResponse::SeeOther()
        .insert_header(("Location", RedirectTarget::Home.path().into_owned()))
        .finish()
}

async fn reissue_verification(
    user: &UserRow,
    cfg: &web::Data<SiteConfig>,
    token_key: &str,
    pool: &SqlitePool,
) -> HttpResponse {
    log::info!(
        "login: re-issuing verification for unverified user {}",
        user.id
    );

    match issue_and_send_token(cfg, pool, user, token_key, "/confirm", false, PasswordReset).await {
        Ok(()) => redirect_with_error(RedirectTarget::Login, UserNotVerified),
        Err(e) => {
            log::error!("login: re-send failed for user {}: {e}", user.id);
            redirect_with_error(RedirectTarget::Login, ServerError)
        }
    }
}

pub(crate) async fn logout(session: Session) -> HttpResponse {
    session.purge();
    HttpResponse::SeeOther()
        .insert_header(("Location", RedirectTarget::Home.path().into_owned()))
        .finish()
}
