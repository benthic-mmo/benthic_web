use crate::{JekyllAssets, SiteConfig, SmtpConfig, SmtpTls};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Attachment, MultiPart, SinglePart, header::ContentType},
    transport::smtp::authentication::Credentials,
};
use log::{error, warn};
use std::path::Path as StdPath;
use thiserror::Error;

const EMAIL_CONFIRM: &str = include_str!("../../site/_site/emails/confirmation.html");
const EMAIL_PASSWORD_RESET: &str = include_str!("../../site/_site/emails/password_reset.html");
const EMAIL_ACCESS_REQUEST: &str = include_str!("../../site/_site/emails/user_access_request.html");

const LOGO_CID: &str = "logo@logo.example";

#[derive(Debug, Error)]
pub(crate) enum EmailError {
    #[error("invalid from address: {0}")]
    InvalidFrom(#[source] lettre::address::AddressError),
    #[error("invalid recipient address: {0}")]
    InvalidTo(#[source] lettre::address::AddressError),
    #[error("failed to build message: {0}")]
    Build(#[source] lettre::error::Error),
    #[error("failed to build SMTP transport: {0}")]
    Transport(#[source] lettre::transport::smtp::Error),
    #[error("failed to send: {0}")]
    Send(#[source] lettre::transport::smtp::Error),
    #[error("logo `{0}` missing from embedded site")]
    LogoMissing(String),
}

pub(crate) type EmailResult<T> = Result<T, EmailError>;

#[derive(Debug, Clone, Copy)]
pub(crate) enum ChallengeEmailType {
    Confirmation,
    PasswordReset,
}

impl ChallengeEmailType {
    fn template(self) -> &'static str {
        match self {
            Self::Confirmation => EMAIL_CONFIRM,
            Self::PasswordReset => EMAIL_PASSWORD_RESET,
        }
    }

    fn subject(self, cfg: &SiteConfig) -> String {
        match self {
            Self::Confirmation => format!(
                "{} Confirm your {} account",
                cfg.email.subject_prefix, cfg.grid_name,
            ),
            Self::PasswordReset => format!(
                "{} Reset your {} password",
                cfg.email.subject_prefix, cfg.grid_name,
            ),
        }
    }
}

fn render_confirm_email(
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

fn render_access_request_email(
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

fn logo_bytes(cfg: &SiteConfig) -> EmailResult<Vec<u8>> {
    let key = cfg
        .logo_email
        .trim_start_matches('/')
        .trim_start_matches("./");

    let asset =
        JekyllAssets::get(key).ok_or_else(|| EmailError::LogoMissing(cfg.logo_email.clone()))?;

    Ok(asset.data.into_owned())
}

fn build_message(
    cfg: &SiteConfig,
    to: &str,
    subject: String,
    html: String,
) -> EmailResult<Message> {
    let from = format!("{} <{}>", cfg.email.from_name, cfg.email.from_address)
        .parse()
        .map_err(EmailError::InvalidFrom)?;

    let to_addr = to.parse().map_err(EmailError::InvalidTo)?;

    let mut builder = Message::builder().from(from).to(to_addr).subject(subject);

    if let Some(reply) = &cfg.email.reply_to {
        match reply.parse() {
            Ok(addr) => builder = builder.reply_to(addr),
            Err(e) => warn!("email: invalid reply_to `{reply}`, omitting: {e}"),
        }
    }

    let logo_bytes = logo_bytes(cfg)?;
    let logo_filename = StdPath::new(&cfg.logo_email)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("logo.png")
        .to_string();

    builder
        .multipart(
            MultiPart::related()
                .singlepart(SinglePart::html(html))
                .singlepart(
                    Attachment::new_inline_with_name(LOGO_CID.to_string(), logo_filename)
                        .body(logo_bytes, ContentType::parse("image/png").unwrap()),
                ),
        )
        .map_err(EmailError::Build)
}

pub(crate) async fn send_challenge_email(
    cfg: &SiteConfig,
    to: &str,
    first_name: &str,
    url: &str,
    email_type: ChallengeEmailType,
) -> EmailResult<()> {
    let html = render_confirm_email(cfg, first_name, url, email_type);
    let subject = email_type.subject(cfg);
    let email = build_message(cfg, to, subject, html)?;

    let mailer = build_mailer(&cfg.email.smtp)?;
    mailer.send(email).await.map_err(EmailError::Send)?;
    Ok(())
}

pub(crate) async fn send_access_request_email(
    cfg: &SiteConfig,
    to: &str,
    first_name: &str,
    request_first_name: &str,
    request_last_name: &str,
    request_email: &str,
    reason: &str,
) -> EmailResult<()> {
    let subject = format!(
        "{} New access request for {}",
        cfg.email.subject_prefix, cfg.grid_name,
    );
    let html = render_access_request_email(
        cfg,
        first_name,
        request_first_name,
        request_last_name,
        request_email,
        reason,
    );
    let email = build_message(cfg, to, subject, html)?;

    let mailer = build_mailer(&cfg.email.smtp)?;
    mailer.send(email).await.map_err(EmailError::Send)?;
    Ok(())
}

fn build_mailer(smtp: &SmtpConfig) -> EmailResult<AsyncSmtpTransport<Tokio1Executor>> {
    let creds = Credentials::new(smtp.user.clone(), smtp.pass.clone());

    let builder = match smtp.tls {
        SmtpTls::Starttls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&smtp.host)
            .map_err(|e| {
                error!("email: starttls_relay({}) failed: {e}", smtp.host);
                EmailError::Transport(e)
            })?,
        SmtpTls::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&smtp.host).map_err(|e| {
            error!("email: relay({}) failed: {e}", smtp.host);
            EmailError::Transport(e)
        })?,
        SmtpTls::Plain => {
            if !smtp.pass.is_empty() {
                warn!("email: plaintext SMTP with credentials — do not use in production");
            }
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&smtp.host)
        }
    };

    Ok(builder.port(smtp.port).credentials(creds).build())
}
