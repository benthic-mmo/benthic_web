use crate::routes::email::ChallengeEmailType::Confirmation;
use crate::routes::email::send_access_request_email;
use crate::routes::errors::AppError::SignupsClosed;
use crate::routes::info::AppInfo::RequestReceived;
use crate::routes::moderation::{ApproveError, approve_and_send};
use crate::{Permission, SignupStatus};
use crate::{
    SiteConfig,
    db::{self, UpsertOutcome},
    routes::email::send_challenge_email,
    routes::errors::{
        AppError::{
            DbError, EmailSendFailed, InvalidEmailFormat, MissingCredentials,
            TokenGenerationFailed, UsernameTaken,
        },
        redirect_with_error,
    },
    routes::info::{
        AppInfo::{AlreadyRegistered, CheckEmail},
        redirect_with_info,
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
        return redirect_with_error("/signup", InvalidEmailFormat, None);
    }

    let first_name = form.first_name.trim();
    let last_name = form.last_name.trim();
    if first_name.is_empty() || last_name.is_empty() {
        return redirect_with_error("/signup", MissingCredentials, None);
    }

    // if the account is being made with the admin email, set it as the admin
    let role = match cfg.admin_email.as_deref() {
        Some(admin) if admin.eq_ignore_ascii_case(&form.email) => {
            log::warn!(
                "signup: admin account being created for configured admin_email={}",
                form.email,
            );
            Permission::Admin as i64
        }
        _ => Permission::User as i64,
    };

    let token =
        match generate_token_with_expiration(form.email.clone(), token_key.get_ref().clone(), 3600)
        {
            Ok(t) => t,
            Err(e) => return redirect_with_error("/signup", TokenGenerationFailed, Some(&e)),
        };

    let (user_id, is_refresh) = match db::upsert_pending_user(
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
            return redirect_with_info("/signup", AlreadyRegistered);
        }
        Ok(UpsertOutcome::UsernameTaken) => {
            return redirect_with_error("/signup", UsernameTaken, None);
        }
        Err(e) => return redirect_with_error("/signup", DbError, Some(&e)),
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
        return redirect_with_error("/signup", EmailSendFailed, None);
    }

    redirect_with_info("/signup", CheckEmail)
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
        return redirect_with_error("/signup", SignupsClosed, None);
    }

    if !is_valid_email(&form.email) {
        return redirect_with_error("/signup", InvalidEmailFormat, None);
    }

    let first_name = form.first_name.trim();
    let last_name = form.last_name.trim();
    if first_name.is_empty() || last_name.is_empty() {
        return redirect_with_error("/signup", MissingCredentials, None);
    }

    let is_admin_email = cfg
        .admin_email
        .as_deref()
        .map(|admin| admin.eq_ignore_ascii_case(&form.email))
        .unwrap_or(false);

    let role = if is_admin_email {
        log::warn!(
            "request_access: admin email requested access, auto-approving, email={}",
            form.email,
        );
        Permission::Admin as i64
    } else {
        Permission::User as i64
    };

    let id = match db::insert_access_request(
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
            return redirect_with_info("/signup", AlreadyRegistered);
        }
        Ok(UpsertOutcome::UsernameTaken) => {
            return redirect_with_error("/signup", UsernameTaken, None);
        }
        Err(e) => {
            log::error!("request_access: insert failed: {e}");
            return redirect_with_error("/signup", DbError, Some(&e));
        }
    };

    if is_admin_email {
        let target = match db::find_by_id(pool.get_ref(), id).await {
            Ok(Some(u)) => u,
            Ok(None) => return redirect_with_error("/signup", DbError, None),
            Err(e) => return redirect_with_error("/signup", DbError, Some(&e)),
        };

        return match approve_and_send(&cfg, pool.get_ref(), token_key.get_ref(), &target).await {
            Ok(()) => {
                log::warn!("request_access: admin account auto-approved, id={id}");
                redirect_with_info("/login", CheckEmail)
            }
            Err(ApproveError::NotFound) => redirect_with_info("/login", CheckEmail),
            Err(ApproveError::Email(e)) => {
                log::error!("request_access: admin approval send failed: {e}, id={id}");
                redirect_with_error("/signup", EmailSendFailed, None)
            }
            Err(ApproveError::Token(_)) => {
                redirect_with_error("/signup", TokenGenerationFailed, None)
            }
            Err(ApproveError::Db(e)) => {
                log::error!("request_access: admin approval db failed: {e}, id={id}");
                redirect_with_error("/signup", DbError, Some(&e))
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
    redirect_with_info("/", RequestReceived)
}

async fn notify_staff_of_access_request(
    cfg: &web::Data<SiteConfig>,
    pool: &web::Data<SqlitePool>,
    first_name: &str,
    last_name: &str,
    email: &str,
    reason: &str,
) {
    let staff = match db::get_moderators_and_admin_emails(pool).await {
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
