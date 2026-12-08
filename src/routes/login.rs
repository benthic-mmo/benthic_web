use actix_session::Session;
use actix_web::{
    HttpResponse,
    web::{self, Form},
};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::{
    Permission, SiteConfig, UserSession, db,
    routes::auth::verify_password,
    routes::email::ChallengeEmailType::PasswordReset,
    routes::errors::{
        AppError::{
            AccountDisabled, DbError, InvalidCredentials, MissingCredentials, ServerError,
            SessionError, UserNotVerified,
        },
        redirect_with_error,
    },
    routes::password::issue_and_send_token,
};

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
        return redirect_with_error("/login", MissingCredentials, None);
    }

    let user = match db::find_by_username(pool.get_ref(), first_name, last_name).await {
        Ok(Some(u)) => u,
        Ok(None) => return redirect_with_error("/login", InvalidCredentials, None),
        Err(e) => return redirect_with_error("/login", DbError, Some(&e)),
    };

    let Some(stored_hash) = user.password_hash.as_deref() else {
        return redirect_with_error("/login", InvalidCredentials, None);
    };

    if !verify_password(password, stored_hash) {
        return redirect_with_error("/login", InvalidCredentials, None);
    }

    if !user.enabled {
        return redirect_with_error("/login", AccountDisabled, None);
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
        return redirect_with_error("/login", SessionError, Some(&e));
    }
    if let Err(e) = db::set_last_login(pool.get_ref(), user.id).await {
        log::error!("login: set_last_login failed: {e}, user_id={}", user.id);
    }
    HttpResponse::SeeOther()
        .insert_header(("Location", "/"))
        .finish()
}

async fn reissue_verification(
    user: &db::UserRow,
    cfg: &web::Data<SiteConfig>,
    token_key: &web::Data<String>,
    pool: &web::Data<SqlitePool>,
) -> HttpResponse {
    log::info!(
        "login: re-issuing verification for unverified user {}",
        user.id
    );

    match issue_and_send_token(
        cfg,
        pool.get_ref(),
        user,
        token_key.get_ref(),
        "/confirm",
        false,
        PasswordReset,
    )
    .await
    {
        Ok(()) => redirect_with_error("/login", UserNotVerified, None),
        Err(e) => {
            log::error!("login: re-send failed: {e}, {}", user.id);
            redirect_with_error("/login", ServerError, Some(&*e))
        }
    }
}

pub(crate) async fn logout(session: Session) -> HttpResponse {
    session.purge();
    HttpResponse::SeeOther()
        .insert_header(("Location", "/"))
        .finish()
}
