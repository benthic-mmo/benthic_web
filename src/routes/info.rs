use actix_web::HttpResponse;
use log::info;

#[derive(Debug)]
pub enum AppInfo {
    CheckEmail,
    AlreadyRegistered,
    PasswordUpdated,
    EmailUpdated,
    NameUpdated,
    UserDeleted,
    ResetLinkSet,
    RequestReceived,
    ApprovalSent,
    AlreadyVerified,
    RoleUpdated,
    LoginAlreadyEnabled,
    LoginAlreadyDisabled,
    LoginDisabled,
    LoginEnabled,
    UserMarkedForDeletion,
}

impl AppInfo {
    pub fn code(&self) -> &'static str {
        match self {
            Self::CheckEmail => "check_email",
            Self::AlreadyRegistered => "already_registered",
            Self::PasswordUpdated => "password_updated",
            Self::EmailUpdated => "email_updated",
            Self::NameUpdated => "name_updated",
            Self::UserDeleted => "user_deleted",
            Self::ResetLinkSet => "reset_link_set",
            Self::RequestReceived => "account_request_received",
            Self::ApprovalSent => "account_request_approved",
            Self::AlreadyVerified => "user_already_verified",
            Self::RoleUpdated => "role_updated",
            Self::LoginAlreadyEnabled => "login_already_enabled",
            Self::LoginAlreadyDisabled => "login_already_disabled",
            Self::LoginDisabled => "login_disabled",
            Self::LoginEnabled => "login_enabled",
            Self::UserMarkedForDeletion => "user_marked_for_deletion",
        }
    }
}

pub(crate) fn redirect_with_info(path: &str, code: AppInfo) -> HttpResponse {
    let key = code.code();
    let separator = if path.contains('?') { '&' } else { '?' };
    let location = format!("{path}{separator}info={key}");

    info!(
        target: "redirect_info",
        "redirecting with info: path={} code={} variant={:?}",
        path,
        key,
        code,
    );

    HttpResponse::SeeOther()
        .insert_header(("Location", location))
        .finish()
}
