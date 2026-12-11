mod registration_db;

use crate::routes::email::ChallengeEmailType::Confirmation;
use crate::routes::moderation::users_db::get_moderators_and_admin_emails;
use crate::routes::moderation::users_moderation::{ApproveError, approve_and_send};
use crate::{
    Permission, RedirectTarget, SignupStatus, SiteConfig,
    notices::{
        AppError::{
            DbError, EmailBanned, EmailSendFailed, InvalidEmailFormat, MissingCredentials,
            SignupsClosed, TokenGenerationFailed, UsernameTaken,
        },
        AppInfo::{AlreadyRegistered, CheckEmail, RequestReceived},
        redirect_with_error, redirect_with_info,
    },
    routes::{
        email::{send_access_request_email, send_challenge_email},
        registration::registration_db::{
            insert_access_request, is_email_banned, upsert_pending_user,
        },
        routes_db::{UpsertOutcome, find_by_id},
    },
};
use actix_web::{
    HttpResponse,
    web::{self, Form},
};
use confirm_email::generate_token_with_expiration;
use serde::Deserialize;
use sqlx::SqlitePool;
use validator_rs::is_valid_email;

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.route("/request_access", web::post().to(request_access))
        .route("/signup", web::post().to(signup));
}

#[derive(Deserialize)]
pub(crate) struct SignupForm {
    pub first_name: String,
    pub last_name: String,
    pub email: String,
}

pub(crate) async fn signup(
    form: Form<SignupForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    if !is_valid_email(&form.email) {
        return redirect_with_error(RedirectTarget::Signup, InvalidEmailFormat);
    }

    match is_email_banned(pool.get_ref(), &form.email).await {
        Ok(true) => {
            log::warn!("signup: registration attempted with banned email");
            return redirect_with_error(RedirectTarget::Signup, EmailBanned);
        }
        Ok(false) => {}
        Err(e) => {
            log::error!("signup: failed checking email ban: {e}");
            return redirect_with_error(RedirectTarget::Signup, DbError);
        }
    }

    let first_name = form.first_name.trim();
    let last_name = form.last_name.trim();
    if first_name.is_empty() || last_name.is_empty() {
        return redirect_with_error(RedirectTarget::Signup, MissingCredentials);
    }

    // if the account is being made with the admin email, set it as the admin
    let role = if cfg.admin_email.eq_ignore_ascii_case(&form.email) {
        log::warn!(
            "signup: admin account being created for configured admin_email={}",
            form.email,
        );
        Permission::Admin as i64
    } else {
        Permission::User as i64
    };

    let token =
        match generate_token_with_expiration(form.email.clone(), token_key.get_ref().clone(), 3600)
        {
            Ok(t) => t,
            Err(e) => {
                log::error!(
                    "signup: token generation failed for email {}: {e}",
                    form.email
                );
                return redirect_with_error(RedirectTarget::Signup, TokenGenerationFailed);
            }
        };

    let (user_id, is_refresh) = match upsert_pending_user(
        pool.get_ref(),
        first_name,
        last_name,
        &form.email,
        &token,
        role,
    )
    .await
    {
        Ok(UpsertOutcome::Created(id)) => (id, false),
        Ok(UpsertOutcome::Refreshed(id)) => (id, true),
        Ok(UpsertOutcome::EmailTaken) => {
            return redirect_with_info(RedirectTarget::Signup, AlreadyRegistered);
        }
        Ok(UpsertOutcome::UsernameTaken) => {
            return redirect_with_error(RedirectTarget::Signup, UsernameTaken);
        }
        Err(e) => {
            log::error!("signup: upsert_pending_user failed for {}: {e}", form.email);
            return redirect_with_error(RedirectTarget::Signup, DbError);
        }
    };

    let confirmation_url = format!(
        "{}/confirm?token={}",
        cfg.base_url.trim_end_matches('/'),
        token
    );

    if let Err(e) = send_challenge_email(
        &cfg,
        &form.email,
        first_name,
        &confirmation_url,
        Confirmation,
    )
    .await
    {
        log::error!("signup: email send failed: {e} (user_id={user_id}, is_refresh={is_refresh})");
        return redirect_with_error(RedirectTarget::Signup, EmailSendFailed);
    }

    redirect_with_info(RedirectTarget::Signup, CheckEmail)
}

#[derive(Deserialize)]
pub struct RequestAccessForm {
    pub first_name: String,
    pub last_name: String,
    pub reason: String,
    pub email: String,
}

pub async fn request_access(
    form: Form<RequestAccessForm>,
    cfg: web::Data<SiteConfig>,
    token_key: web::Data<String>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    if cfg.signups_allowed != SignupStatus::Request {
        return redirect_with_error(RedirectTarget::Signup, SignupsClosed);
    }

    if !is_valid_email(&form.email) {
        return redirect_with_error(RedirectTarget::Signup, InvalidEmailFormat);
    }

    let first_name = form.first_name.trim();
    let last_name = form.last_name.trim();
    if first_name.is_empty() || last_name.is_empty() {
        return redirect_with_error(RedirectTarget::Signup, MissingCredentials);
    }

    let is_admin_email = cfg.admin_email.eq_ignore_ascii_case(&form.email);

    let role = if is_admin_email {
        log::warn!(
            "request_access: admin email requested access, auto-approving, email={}",
            form.email,
        );
        Permission::Admin as i64
    } else {
        Permission::User as i64
    };

    let id = match insert_access_request(
        pool.get_ref(),
        first_name,
        last_name,
        &form.email,
        &form.reason,
        role,
    )
    .await
    {
        Ok(UpsertOutcome::Created(id)) | Ok(UpsertOutcome::Refreshed(id)) => id,
        Ok(UpsertOutcome::EmailTaken) => {
            return redirect_with_info(RedirectTarget::Signup, AlreadyRegistered);
        }
        Ok(UpsertOutcome::UsernameTaken) => {
            return redirect_with_error(RedirectTarget::Signup, UsernameTaken);
        }
        Err(e) => {
            log::error!(
                "request_access: insert_access_request failed for {}: {e}",
                form.email
            );
            return redirect_with_error(RedirectTarget::Signup, DbError);
        }
    };

    if is_admin_email {
        let target = match find_by_id(pool.get_ref(), id).await {
            Ok(Some(u)) => u,
            Ok(None) => {
                log::error!("request_access: just-inserted user id={id} vanished before approval");
                return redirect_with_error(RedirectTarget::Signup, DbError);
            }
            Err(e) => {
                log::error!("request_access: find_by_id failed for id={id}: {e}");
                return redirect_with_error(RedirectTarget::Signup, DbError);
            }
        };

        return match approve_and_send(&cfg, pool.get_ref(), token_key.get_ref(), &target).await {
            Ok(()) => {
                log::warn!("request_access: admin account auto-approved, id={id}");
                redirect_with_info(RedirectTarget::Login, CheckEmail)
            }
            Err(ApproveError::NotFound) => redirect_with_info(RedirectTarget::Login, CheckEmail),
            Err(ApproveError::Email(e)) => {
                log::error!("request_access: admin approval send failed: {e}, id={id}");
                redirect_with_error(RedirectTarget::Signup, EmailSendFailed)
            }
            Err(ApproveError::Token(e)) => {
                log::error!("request_access: admin approval token gen failed: {e}, id={id}");
                redirect_with_error(RedirectTarget::Signup, TokenGenerationFailed)
            }
            Err(ApproveError::Db(e)) => {
                log::error!("request_access: admin approval db failed: {e}, id={id}");
                redirect_with_error(RedirectTarget::Signup, DbError)
            }
        };
    }

    log::info!(
        "request_access: pending request id={id}, email={}",
        form.email
    );
    notify_staff_of_access_request(
        &cfg,
        &pool,
        first_name,
        last_name,
        &form.email,
        &form.reason,
    )
    .await;
    redirect_with_info(RedirectTarget::Home, RequestReceived)
}

async fn notify_staff_of_access_request(
    cfg: &SiteConfig,
    pool: &SqlitePool,
    first_name: &str,
    last_name: &str,
    email: &str,
    reason: &str,
) {
    let staff = match get_moderators_and_admin_emails(pool).await {
        Ok(staff) => staff,
        Err(e) => {
            log::error!("Failed to retrieve staff for access request notification: {e}");
            return;
        }
    };

    for member in staff {
        // Don't send the notification to the person who just signed up.
        if member.email.eq_ignore_ascii_case(email) {
            continue;
        }

        if let Err(e) = send_access_request_email(
            cfg,
            &member.email,
            &member.first_name,
            first_name,
            last_name,
            email,
            reason,
        )
        .await
        {
            log::error!(
                "Failed to notify staff member {} about access request: {e}",
                member.email
            );
        }
    }
}
