use std::path::PathBuf;

use crate::{
    SiteConfig,
    plugins::{
        bans::PageQuery,
        reports_db::{AbuseReportRow, list_reports_page},
    },
    render_page,
    routes::auth::RequireModerator,
};
use actix_web::{HttpResponse, web};
use log::error;
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};

const PER_PAGE: i64 = 25;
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
const JEKYLL_PLUGINS_REPORTS: &str = "plugins/reports/index.html";
const PATH_REPORTS: &str = "/plugins/reports";
const PAGER_TPL: &str = include_str!("../../site/_includes/moderation/pager.html");
const REPORT_ROW_TPL: &str = include_str!("../../site/_includes/moderation/report_row.html");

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

    let report_rows = reports
        .iter()
        .map(render_report)
        .collect::<Vec<_>>()
        .join("\n");

    let Some(shell) = crate::JekyllAssets::get(JEKYLL_PLUGINS_REPORTS) else {
        error!(
            "moderation_reports: {} template missing",
            JEKYLL_PLUGINS_REPORTS
        );

        return HttpResponse::InternalServerError().body("Moderation reports template missing");
    };

    let mut html = String::from_utf8_lossy(&shell.data)
        .replace("__REPORT_COUNT__", &total.to_string())
        .replace("__REPORT_ROWS__", &report_rows);

    html = html.replace(
        "<!--REPORT_PAGER-->",
        &render_pager(page, total, PATH_REPORTS),
    );

    render_page(&html, Some(&actor.0), config)
}
use std::fmt::Display;

fn report_field(label: &str, value: &str) -> String {
    format!("<p><strong>{}</strong> {}</p>", label, esc(value))
}

fn optional_report_field(label: &str, value: Option<&str>) -> String {
    match value.filter(|v| !v.trim().is_empty()) {
        Some(value) => report_field(label, value),
        None => String::new(),
    }
}

fn optional_report_value<T: Display>(label: &str, value: Option<T>) -> String {
    match value {
        Some(value) => report_field(label, &value.to_string()),
        None => String::new(),
    }
}

fn report_section(title: &str, content: Option<&str>) -> String {
    match content.filter(|v| !v.trim().is_empty()) {
        Some(content) => format!(
            r#"
            <div class="report-section">
                <h4>{}</h4>
                <p>{}</p>
            </div>
            "#,
            title,
            esc(content)
        ),
        None => String::new(),
    }
}

fn report_status_class(status: &str) -> &'static str {
    match status {
        "open" => "status-open",
        "reviewed" => "status-reviewed",
        "actioned" => "status-actioned",
        "dismissed" => "status-dismissed",
        _ => "status-unknown",
    }
}

fn render_report(report: &AbuseReportRow) -> String {
    let report_grid = [
        report_field("Reporter ID:", &report.reporter_id),
        optional_report_field("Reported User ID:", report.abuser_id.as_deref()),
        report_field("Report Type:", &report.report_type.to_string()),
        report_field("Category:", &report.category.to_string()),
        report_field("Region:", &report.region_name),
        optional_report_field("Object ID:", report.object_id.as_deref()),
        optional_report_value("Position X:", report.position_x),
        optional_report_value("Position Y:", report.position_y),
        optional_report_value("Position Z:", report.position_z),
        optional_report_field("Screenshot ID:", report.screenshot_id.as_deref()),
        report_field("Created:", &report.created_at),
        optional_report_field("Reviewed By:", report.reviewed_by.as_deref()),
        optional_report_field("Reviewed At:", report.reviewed_at.as_deref()),
    ]
    .into_iter()
    .filter(|field| !field.is_empty())
    .collect::<Vec<_>>()
    .join("\n");

    let status_class = report_status_class(&report.status);

    let check_flags = report_field("Check Flags:", &report.check_flags.to_string());

    REPORT_ROW_TPL
        .replace("__REPORT_ID__", &report.id.to_string())
        .replace("__REPORTER_ID__", &esc(&report.reporter_id))
        .replace(
            "__REPORTED_USER_ID__",
            &report.abuser_id.as_deref().map(esc).unwrap_or_default(),
        )
        .replace("__CATEGORY__", &report.category.to_string())
        .replace("__REPORT_CREATED__", &esc(&report.created_at))
        .replace("__STATUS__", &esc(&report.status))
        .replace("__STATUS_CLASS__", status_class)
        .replace("__REPORT_GRID__", &report_grid)
        .replace("__CHECK_FLAGS__", &check_flags)
        .replace(
            "__SUMMARY_SECTION__",
            &report_section("Summary", report.summary.as_deref()),
        )
        .replace(
            "__DETAILS_SECTION__",
            &report_section("Details", report.details.as_deref()),
        )
        .replace(
            "__BAN_USER_ACTION__",
            &report
                .abuser_id
                .as_deref()
                .map(|_| {
                    format!(
                        r#"
                        <form action="/plugins/reports/ban-user" method="POST">
                            <input type="hidden" name="report_id" value="{}">
                            <input type="hidden" name="user_id" value="{}">
                            <button type="submit" class="button button-danger">
                                Ban User
                            </button>
                        </form>
                        "#,
                        report.id,
                        esc(report.abuser_id.as_deref().unwrap_or_default())
                    )
                })
                .unwrap_or_default(),
        )
        .replace(
            "__BAN_INSTANCE_ACTION__",
            &report
                .object_id
                .as_deref()
                .map(|object_id| {
                    format!(
                        r#"
                        <form action="/plugins/reports/ban-instance" method="POST">
                            <input type="hidden" name="report_id" value="{}">
                            <input type="hidden" name="object_id" value="{}">
                            <button type="submit" class="button button-danger">
                                Ban Instance
                            </button>
                        </form>
                        "#,
                        report.id,
                        esc(object_id)
                    )
                })
                .unwrap_or_default(),
        )
}

fn esc(value: &str) -> String {
    html_escape::encode_text(value).into_owned()
}

fn render_pager(current: i64, total_items: i64, base_path: &str) -> String {
    let last = ((total_items + PER_PAGE - 1) / PER_PAGE).max(1);

    if last == 1 {
        return String::new();
    }

    let current = current.clamp(1, last);

    let previous = if current > 1 {
        format!(
            r#"<a class="page-btn" href="{base}?page={page}" rel="prev">‹ Prev</a>"#,
            base = base_path,
            page = current - 1,
        )
    } else {
        r#"<span class="page-btn is-disabled" aria-disabled="true">‹ Prev</span>"#.to_string()
    };

    let next = if current < last {
        format!(
            r#"<a class="page-btn" href="{base}?page={page}" rel="next">Next ›</a>"#,
            base = base_path,
            page = current + 1,
        )
    } else {
        r#"<span class="page-btn is-disabled" aria-disabled="true">Next ›</span>"#.to_string()
    };

    PAGER_TPL
        .replace("__PREV__", &previous)
        .replace("__NEXT__", &next)
        .replace("__CURRENT__", &current.to_string())
        .replace("__LAST__", &last.to_string())
}
