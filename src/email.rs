use crate::{SiteConfig, SmtpConfig, SmtpTls};
use actix_web::web::{self};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::header::ContentType,
    transport::smtp::authentication::Credentials,
};
use log::{error, info, warn};

const EMAIL_CONFIRM: &str = include_str!("../site/_site/emails/confirmation.html");

fn render_confirm_email(cfg: &SiteConfig, first_name: &str, url: &str) -> String {
    EMAIL_CONFIRM
        .replace("__FIRST_NAME__", first_name)
        .replace("__GRID_NAME__", &cfg.grid_name)
        .replace("__CONFIRM_URL__", url)
}

pub(crate) async fn send_challenge_email(
    cfg: &web::Data<SiteConfig>,
    to: &str,
    first_name: &str,
    url: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let from = match format!("{} <{}>", cfg.email.from_name, cfg.email.from_address).parse() {
        Ok(addr) => addr,
        Err(e) => {
            error!(
                "email: invalid from address `{} <{}>`: {e}",
                cfg.email.from_name, cfg.email.from_address
            );
            return Err(Box::new(e));
        }
    };

    let to_addr = match to.parse() {
        Ok(addr) => addr,
        Err(e) => {
            error!("email: invalid recipient address `{to}`: {e}");
            return Err(Box::new(e));
        }
    };

    let mut builder = Message::builder()
        .from(from)
        .to(to_addr)
        .subject(format!(
            "{} Confirm your {} account",
            cfg.email.subject_prefix, cfg.grid_name,
        ))
        .header(ContentType::TEXT_HTML);

    if let Some(reply) = &cfg.email.reply_to {
        match reply.parse() {
            Ok(addr) => builder = builder.reply_to(addr),
            Err(e) => {
                warn!("email: invalid reply_to `{reply}`, omitting: {e}");
            }
        }
    }

    let body = render_confirm_email(cfg, first_name, url);
    let email = match builder.body(body) {
        Ok(m) => m,
        Err(e) => {
            error!("email: failed to build message for {to}: {e}");
            return Err(e.into());
        }
    };

    let mailer = match build_mailer(&cfg.email.smtp) {
        Ok(m) => m,
        Err(e) => {
            error!(
                "email: failed to build mailer (host={}, port={}, tls={:?}): {e}",
                cfg.email.smtp.host, cfg.email.smtp.port, cfg.email.smtp.tls
            );
            return Err(e);
        }
    };

    info!(
        "email: sending confirmation to {to} via {}:{} ({:?})",
        cfg.email.smtp.host, cfg.email.smtp.port, cfg.email.smtp.tls
    );
    if let Err(e) = mailer.send(email).await {
        error!(
            "email: send failed to {to} via {}:{} ({:?}): {e}",
            cfg.email.smtp.host, cfg.email.smtp.port, cfg.email.smtp.tls
        );
        return Err(e.into());
    }

    info!("email: confirmation sent to {to}");
    Ok(())
}

fn build_mailer(
    smtp: &SmtpConfig,
) -> Result<AsyncSmtpTransport<Tokio1Executor>, Box<dyn std::error::Error>> {
    let creds = Credentials::new(smtp.user.clone(), smtp.pass.clone());

    let builder = match smtp.tls {
        SmtpTls::Starttls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&smtp.host)
            .map_err(|e| {
                error!("email: starttls_relay({}) failed: {e}", smtp.host);
                e
            })?,
        SmtpTls::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&smtp.host).map_err(|e| {
            error!("email: relay({}) failed: {e}", smtp.host);
            e
        })?,
        SmtpTls::Plain => {
            if smtp.pass.len() > 0 {
                warn!("email: plaintext SMTP with credentials — do not use in production");
            }
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&smtp.host)
        }
    };

    Ok(builder.port(smtp.port).credentials(creds).build())
}
