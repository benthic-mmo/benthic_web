use actix_web::HttpResponse;
use log::{debug, info, warn};
use thiserror::Error;

macro_rules! error_table {
    ($mac:ident) => {
        $mac! {
            // login
            (SessionError,               "session_error",               "Session failed to initialize. Please try again."),
            (MissingCredentials,         "missing_credentials",         "Please fill in all fields."),
            (InvalidCredentials,         "invalid_credentials",         "Incorrect name or password."),

            // signup
            (InvalidEmailFormat,         "invalid_email_format",        "Invalid email format."),
            (TokenGenerationFailed,      "token_generation_failed",     "Failed to generate token. Please contact the admin."),
            (ServerConfigError,          "server_config_error",         "Server configuration error. Please contact the admin."),
            (EmailSendFailed,            "email_send_failed",           "Failed to send challenge email. Please contact the admin."),

            // database
            (DbError,                    "db_error",                    "A database error occurred. Please try again."),

            // confirm / set_password
            (InvalidOrExpiredToken,      "invalid_or_expired_token",    "That link is invalid or has expired. Please sign up again."),
            (PasswordTooShort,           "password_too_short",          "Password must be at least 8 characters."),
            (PasswordsDontMatch,         "passwords_dont_match",        "Passwords do not match."),
            (ServerError,                "server_error",                "Something went wrong. Please try again."),

            (UsernameTaken,              "username_taken",              "That name is already registered. Please choose another one."),
            (EmailTaken,                 "email_taken",                 "That email is already registered. Please use a different one."),
            (EmailsDontMatch,            "emails_dont_match",           "The two email addresses do not match."),

            (UserNotVerified,            "user_not_verified",           "Your email is not verified. We're resending a challenge email to reactivate your account."),
            (Forbidden,                  "forbidden",                   "You don't have permission to do that."),
            (NotFound,                   "not_found",                   "Not found."),

            (SignupsClosed,              "signups_closed",              "Signups for this server are closed."),
            (RoleUnchanged,              "role_unchanged",              "The user's role was not changed."),
            (BadRequest,                 "bad_request",                 "Bad request."),
            (AccountDisabled,            "account_disabled",            "This account has been disabled by a moderator. Please contact the admin."),

            // grid / sim account
            (FailedToCreateSimAccount,   "sim_account_failed",          "Could not create your in-world account. Please try again."),
            (FailedToUpdateSimPassword,  "sim_password_update_failed",  "Could not update your in-world password. Please try again."),
            (FailedToDeleteSimAccount,   "sim_delete_failed",            "Could not delete the in-world account. Please try again."),
            (FailedToDisableSimAccount,  "sim_disable_failed",           "Could not disable the in-world account. Please try again."),
            (FailedToEnableSimAccount,   "sim_enable_failed",            "Could not enable the in-world account. Please try again."),
            (GridNotLinked,              "grid_not_linked",              "Your in-world account isn't linked yet. Please try again in a moment."),
            (InvalidBanType,             "invalid_ban_type",             "The selected ban type is invalid."),
            (EmptyBanValue,              "empty_ban_value",              "Enter a value to ban."),
            (InvalidUserId,              "invalid_user_id",              "The User ID must be a valid UUID."),
            (InvalidIpAddress,           "invalid_ip_address",           "The IP address must be a valid IPv4 or IPv6 address."),
            (InvalidId0,                 "invalid_id0",                  "The hardware ID (ID0) is invalid."),
            (InvalidGridUrl,             "invalid_grid_url",             "The grid address must be a valid HTTP or HTTPS URL."),

            (FailedToCreateEmailban,     "email_ban_failed",             "Failed to create email ban"),
            (EmailBanned,                "email_banned",                 "The email you attempted to sign up with is banned."),
        }
    };
}

macro_rules! info_table {
    ($mac:ident) => {
        $mac! {
            // signup / verification
            (CheckEmail,             "check_email",                  "Check your email for the next step."),
            (AlreadyRegistered,      "already_registered",           "You're already registered. Please log in."),
            (RequestReceived,        "account_request_received",     "Your account request was received. We'll be in touch."),
            (ApprovalSent,           "account_request_approved",     "Your account request was approved."),
            (AlreadyVerified,        "user_already_verified",        "Your email is already verified."),

            // account
            (PasswordUpdated,        "password_updated",             "Your password was updated."),
            (EmailUpdated,           "email_updated",                "Your email was updated."),
            (NameUpdated,            "name_updated",                 "Your name was updated."),
            (UserDeleted,            "user_deleted",                 "The user was deleted."),
            (ResetLinkSet,           "reset_link_set",               "A password reset link has been sent."),

            // moderation
            (RoleUpdated,            "role_updated",                 "The user's role was updated."),
            (LoginAlreadyEnabled,    "login_already_enabled",        "Login is already enabled for this account."),
            (LoginAlreadyDisabled,   "login_already_disabled",       "Login is already disabled for this account."),
            (LoginDisabled,          "login_disabled",               "Login has been disabled for this account."),
            (LoginEnabled,           "login_enabled",                "Login has been enabled for this account."),
            (UserMarkedForDeletion,  "user_marked_for_deletion",     "The user has been marked for deletion."),
        }
    };
}

use crate::RedirectTarget;

macro_rules! define_app_error {
    ($( ($variant:ident, $code:literal, $msg:literal), )*) => {
        #[derive(Debug, Error)]
        pub enum AppError {
            $( #[error($msg)] $variant, )*
        }

        impl AppError {
            pub fn code(&self) -> &'static str {
                match self { $( Self::$variant => $code, )* }
            }
            pub fn message(&self) -> &'static str {
                match self { $( Self::$variant => $msg, )* }
            }
            pub const ALL: &'static [AppError] = &[ $( Self::$variant, )* ];
        }
    };
}

error_table!(define_app_error);

impl AppError {
    pub fn is_operational(&self) -> bool {
        matches!(
            self,
            Self::DbError
                | Self::ServerError
                | Self::ServerConfigError
                | Self::EmailSendFailed
                | Self::TokenGenerationFailed
                | Self::FailedToCreateSimAccount
                | Self::FailedToUpdateSimPassword
                | Self::FailedToDeleteSimAccount
                | Self::FailedToDisableSimAccount
                | Self::FailedToEnableSimAccount
                | Self::GridNotLinked
        )
    }
}

macro_rules! define_app_info {
    ($( ($variant:ident, $code:literal, $msg:literal), )*) => {
        #[derive(Debug)]
        pub enum AppInfo {
            $( $variant, )*
        }

        impl AppInfo {
            pub fn code(&self) -> &'static str {
                match self { $( Self::$variant => $code, )* }
            }
            pub fn message(&self) -> &'static str {
                match self { $( Self::$variant => $msg, )* }
            }
            pub const ALL: &'static [AppInfo] = &[ $( Self::$variant, )* ];
        }
    };
}

info_table!(define_app_info);

pub(crate) fn redirect_with_error(target: RedirectTarget, code: AppError) -> HttpResponse {
    let key = code.code();
    let path = target.path();
    let separator = if path.contains('?') { '&' } else { '?' };
    let location = format!("{path}{separator}error={key}");

    if code.is_operational() {
        warn!(target: "redirect_error",
            "path={path} code={key} variant={code:?}");
    } else {
        debug!(target: "redirect_error",
            "path={path} code={key} variant={code:?}");
    }

    HttpResponse::SeeOther()
        .insert_header(("Location", location))
        .finish()
}

pub(crate) fn redirect_with_info(target: RedirectTarget, code: AppInfo) -> HttpResponse {
    let key = code.code();
    let path = target.path();
    let separator = if path.contains('?') { '&' } else { '?' };
    let location = format!("{path}{separator}info={key}");

    info!(
        target: "redirect_info",
        "path={} code={} a{:?}",
        path,
        key,
        code,
    );

    HttpResponse::SeeOther()
        .insert_header(("Location", location))
        .finish()
}

impl AppError {
    pub fn messages_js_body() -> String {
        render_js_object(AppError::ALL.iter().map(|v| (v.code(), v.message())))
    }
}

impl AppInfo {
    pub fn messages_js_body() -> String {
        render_js_object(AppInfo::ALL.iter().map(|v| (v.code(), v.message())))
    }
}

fn render_js_object<'a>(items: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::from("{\n");
    for (code, msg) in items {
        let msg = msg.replace('\\', "\\\\").replace('"', "\\\"");
        out.push_str(&format!("  \"{code}\": \"{msg}\",\n"));
    }
    out.push('}');
    out
}
