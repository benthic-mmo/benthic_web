use actix_web::{HttpResponse, web};
use log::error;
use serde::Deserialize;
use sqlx::SqlitePool;
use url::Url;

use crate::{
    RedirectTarget, SiteConfig,
    main_templates::{PER_PAGE, PageQuery, render_page},
    notices::{AppError, redirect_with_error},
    routes::{
        login::auth::RequireModerator,
        moderation::{
            email_db::{
                create_email_ban, create_email_domain_ban, delete_email_ban,
                delete_email_domain_ban, list_email_bans_page, list_email_domain_bans_page,
            },
            email_templates::{PATH_EMAIL, render_email_page},
        },
    },
};

/// render the moderation email page
pub async fn moderation_email(
    actor: RequireModerator,
    query: web::Query<PageQuery>,
    pool: web::Data<SqlitePool>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let page = query.page.max(1);

    let domain = match list_email_domain_bans_page(pool.get_ref(), page, PER_PAGE).await {
        Ok(result) => result,
        Err(e) => {
            error!("moderation_email: failed loading email domain bans: {e}");

            return HttpResponse::InternalServerError().body("Could not load email domain bans");
        }
    };

    let email = match list_email_bans_page(pool.get_ref(), page, PER_PAGE).await {
        Ok(result) => result,
        Err(e) => {
            error!("moderation_email: failed loading email bans: {e}");

            return HttpResponse::InternalServerError().body("Could not load email bans");
        }
    };

    let html = match render_email_page(&domain, &email, page) {
        Ok(html) => html,
        Err(e) => {
            error!("moderation_email: {e}");
            return HttpResponse::InternalServerError().body("Moderation email template missing");
        }
    };

    render_page(&html, Some(&actor.0), &config)
}

/// remove an email ban
#[derive(Debug, Deserialize)]
pub struct DeleteBanForm {
    pub ban_id: i64,
    pub ban_type: String,
}
pub async fn email_delete_ban(
    _actor: RequireModerator,
    form: web::Form<DeleteBanForm>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let result = match form.ban_type.as_str() {
        "email" => delete_email_ban(pool.get_ref(), form.ban_id).await,
        "email_domain" => delete_email_domain_ban(pool.get_ref(), form.ban_id).await,
        _ => {
            return HttpResponse::BadRequest().body("Invalid email ban type");
        }
    };

    match result {
        Ok(true) => HttpResponse::SeeOther()
            .append_header(("Location", PATH_EMAIL))
            .finish(),

        Ok(false) => HttpResponse::NotFound().body("Email ban not found"),

        Err(e) => {
            error!("email_delete_ban: failed deleting email ban: {e}");
            HttpResponse::InternalServerError().body("Could not delete email ban")
        }
    }
}

/// create an email ban
#[derive(Debug, Deserialize)]
pub struct CreateEmailBanForm {
    pub value: String,
    pub reason: Option<String>,
}
pub async fn email_create_ban(
    actor: RequireModerator,
    form: web::Form<CreateEmailBanForm>,
    pool: web::Data<SqlitePool>,
) -> HttpResponse {
    let value = form.value.trim().to_lowercase();

    if value.is_empty() {
        return redirect_with_error(RedirectTarget::ModerationEmails, AppError::EmptyBanValue);
    }

    let reason = form
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty());

    let result = if value.contains('@') {
        let valid_email = value.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && !domain.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !value.chars().any(char::is_whitespace)
        });

        if !valid_email {
            return redirect_with_error(
                RedirectTarget::ModerationEmails,
                AppError::InvalidEmailFormat,
            );
        }

        create_email_ban(pool.get_ref(), &value, reason, Some(actor.0.id), None).await
    } else {
        let url_input = if value.contains("://") {
            value.clone()
        } else {
            format!("https://{value}")
        };

        let domain = match Url::parse(&url_input) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => match url.host_str() {
                Some(host) if host.contains('.') => host.trim_end_matches('.').to_lowercase(),
                _ => {
                    return redirect_with_error(
                        RedirectTarget::ModerationEmails,
                        AppError::InvalidGridUrl,
                    );
                }
            },
            _ => {
                return redirect_with_error(
                    RedirectTarget::ModerationEmails,
                    AppError::InvalidGridUrl,
                );
            }
        };

        create_email_domain_ban(pool.get_ref(), &domain, reason, Some(actor.0.id), None).await
    };

    match result {
        Ok(_) => HttpResponse::SeeOther()
            .append_header(("Location", PATH_EMAIL))
            .finish(),

        Err(e) => {
            error!("email_create_ban: failed creating email ban: {e}");
            redirect_with_error(
                RedirectTarget::ModerationEmails,
                AppError::FailedToCreateEmailban,
            )
        }
    }
}
