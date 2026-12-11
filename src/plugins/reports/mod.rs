pub(crate) mod reports_db;
pub(crate) mod reports_tempates;

use std::path::PathBuf;

use crate::{
    SiteConfig,
    main_templates::{PER_PAGE, PageQuery},
    plugins::reports::{reports_db::list_reports_page, reports_tempates::render_reports_page},
    render_page,
    routes::login::auth::RequireModerator,
};
use actix_web::{HttpResponse, web};
use log::error;
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};

pub fn configure(reports_db_path: PathBuf) -> impl FnOnce(&mut web::ServiceConfig) {
    move |cfg| {
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_lazy(&format!("sqlite://{}?mode=rw", reports_db_path.display()))
            .expect("invalid reports database URL");

        cfg.service(
            web::resource("/plugins/reports")
                .app_data(web::Data::new(pool))
                .route(web::get().to(moderation_reports)),
        );
    }
}

async fn moderation_reports(
    actor: RequireModerator,
    query: web::Query<PageQuery>,
    pool: web::Data<SqlitePool>,
    config: web::Data<SiteConfig>,
) -> HttpResponse {
    let page = query.page.max(1);

    let (reports, total) = match list_reports_page(pool.get_ref(), page, PER_PAGE).await {
        Ok(result) => result,
        Err(e) => {
            error!("moderation_reports: Failed loading reports: {e}");

            return HttpResponse::InternalServerError().body("Could not load moderation reports");
        }
    };

    let html = match render_reports_page(&reports, total, page) {
        Ok(html) => html,
        Err(e) => {
            error!("moderation_reports: {e}");

            return HttpResponse::InternalServerError().body("Moderation reports template missing");
        }
    };

    render_page(&html, Some(&actor.0), &config)
}
