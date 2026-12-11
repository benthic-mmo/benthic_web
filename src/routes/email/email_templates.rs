use crate::{SiteConfig, routes::email::ChallengeEmailType};

const EMAIL_CONFIRM: &str = include_str!("../../../site/_site/emails/confirmation.html");
const EMAIL_PASSWORD_RESET: &str = include_str!("../../../site/_site/emails/password_reset.html");
const EMAIL_ACCESS_REQUEST: &str =
    include_str!("../../../site/_site/emails/user_access_request.html");

pub(crate) const LOGO_CID: &str = "logo@logo.example";

impl ChallengeEmailType {
    fn template(self) -> &'static str {
        match self {
            Self::Confirmation => EMAIL_CONFIRM,
            Self::PasswordReset => EMAIL_PASSWORD_RESET,
        }
    }
}
pub(crate) fn render_challenge_email(
    cfg: &SiteConfig,
    first_name: &str,
    url: &str,
    email_type: ChallengeEmailType,
) -> String {
    email_type
        .template()
        .replace("__LOGO_CID__", LOGO_CID)
        .replace("__BASE_URL__", &cfg.base_url)
        .replace("__FIRST_NAME__", &html_escape::encode_text(first_name))
        .replace("__GRID_NAME__", &html_escape::encode_text(&cfg.grid_name))
        .replace("__CONFIRM_URL__", &html_escape::encode_text(url))
}

pub(crate) fn render_access_request_email(
    cfg: &SiteConfig,
    recipient_first_name: &str,
    request_first_name: &str,
    request_last_name: &str,
    request_email: &str,
    reason: &str,
) -> String {
    EMAIL_ACCESS_REQUEST
        .replace(
            "__FIRST_NAME__",
            &html_escape::encode_text(recipient_first_name),
        )
        .replace(
            "__REQUEST_FIRST_NAME__",
            &html_escape::encode_text(request_first_name),
        )
        .replace(
            "__REQUEST_LAST_NAME__",
            &html_escape::encode_text(request_last_name),
        )
        .replace(
            "__REQUEST_EMAIL__",
            &html_escape::encode_text(request_email),
        )
        .replace("__REQUEST_REASON__", &html_escape::encode_text(reason))
        .replace("__BASE_URL__", &html_escape::encode_text(&cfg.base_url))
        .replace("__GRID_NAME__", &html_escape::encode_text(&cfg.grid_name))
}
