use crate::main_templates::esc;
use crate::{main_templates::render_pager, plugins::reports::reports_db::AbuseReportRow};
use std::fmt::Display;

const JEKYLL_PLUGINS_REPORTS: &str = "plugins/reports/index.html";
const PATH_REPORTS: &str = "/plugins/reports";

const REPORT_ROW_TPL: &str =
    include_str!("../../../site/_includes/plugins/reports/report_row.html");

/// Render the full reports page from the shell template and row data.
pub(crate) fn render_reports_page(
    reports: &[AbuseReportRow],
    total: i64,
    page: i64,
) -> Result<String, String> {
    let shell = crate::JekyllAssets::get(JEKYLL_PLUGINS_REPORTS)
        .ok_or_else(|| format!("{JEKYLL_PLUGINS_REPORTS} template missing"))?;

    let report_rows = reports
        .iter()
        .map(render_report)
        .collect::<Vec<_>>()
        .join("\n");

    let html = String::from_utf8_lossy(&shell.data)
        .replace("__REPORT_COUNT__", &total.to_string())
        .replace("__REPORT_ROWS__", &report_rows)
        .replace(
            "<!--REPORT_PAGER-->",
            &render_pager(page, total, PATH_REPORTS),
        );

    Ok(html)
}

pub(crate) fn render_report(report: &AbuseReportRow) -> String {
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
