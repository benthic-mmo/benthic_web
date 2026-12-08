use actix_web::HttpResponse;

use log::warn;

use std::error::Error;

pub(crate) fn redirect_with_error(
    path: &str,
    code: AppError,
    source: Option<&(dyn Error + 'static)>,
) -> HttpResponse {
    let key = code.code();
    let separator = if path.contains('?') { '&' } else { '?' };
    let location = format!("{path}{separator}error={key}");

    match source {
        Some(src) => warn!(
            target: "redirect_error",
            "redirecting with error: path={} code={} variant={:?} source={}",
            path,
            key,
            code,
            src,
        ),
        None => warn!(
            target: "redirect_error",
            "redirecting with error: path={} code={} variant={:?}",
            path,
            key,
            code,
        ),
    }

    HttpResponse::SeeOther()
        .insert_header(("Location", location))
        .finish()
}

#[derive(Debug)]
pub enum AppError {
    // login
    SessionError,
    MissingCredentials,
    InvalidCredentials,

    // signup
    InvalidEmailFormat,
    TokenGenerationFailed,
    ServerConfigError,
    EmailSendFailed,

    // database
    DbError,

    // confirm / set_password
    InvalidOrExpiredToken,
    PasswordTooShort,
    PasswordsDontMatch,
    ServerError,

    UsernameTaken,
    EmailTaken,
    EmailsDontMatch,

    UserNotVerified,
    Forbidden,
    NotFound,

    SignupsClosed,
    RoleUnchanged,
    BadRequest,
    AccountDisabled,

    FailedToCreateSimAccount,
    FailedToUpdateSimPassword,
    FailedToDeleteSimAccount,
    FailedToDisableSimAccount,
    FailedToEnableSimAccount,
    GridNotLinked,
}

impl AppError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SessionError => "session_error",
            Self::MissingCredentials => "missing_credentials",
            Self::InvalidCredentials => "invalid_credentials",
            Self::InvalidEmailFormat => "invalid_email_format",
            Self::TokenGenerationFailed => "token_generation_failed",
            Self::ServerConfigError => "server_config_error",
            Self::EmailSendFailed => "email_send_failed",
            Self::DbError => "db_error",
            Self::InvalidOrExpiredToken => "invalid_or_expired_token",
            Self::PasswordTooShort => "password_too_short",
            Self::PasswordsDontMatch => "passwords_dont_match",
            Self::ServerError => "server_error",
            Self::UsernameTaken => "username_taken",
            Self::EmailTaken => "email_taken",
            Self::UserNotVerified => "user_not_verified",
            Self::EmailsDontMatch => "emails_dont_match",
            Self::Forbidden => "forbidden",
            Self::SignupsClosed => "signups_closed",
            Self::NotFound => "not_found",
            Self::RoleUnchanged => "role_unchanged",
            Self::BadRequest => "bad_request",
            Self::AccountDisabled => "account_disabled",
            Self::FailedToCreateSimAccount => "sim_account_failed",
            Self::GridNotLinked => "grid_not_linked",
            Self::FailedToUpdateSimPassword => "sim_password_update_failed",
            Self::FailedToDeleteSimAccount => "sim_delete_failed",
            Self::FailedToDisableSimAccount => "sim_disable_failed",
            Self::FailedToEnableSimAccount => "sim_enable_failed",
        }
    }
}
