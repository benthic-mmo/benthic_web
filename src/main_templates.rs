use actix_session::Session;
use actix_web::{HttpResponse, web};
use serde::Deserialize;

use crate::{Permission, SiteConfig, UserSession};

const SIDEBAR_GUEST: &str = include_str!("../site/_includes/navbars/guest.html");
const SIDEBAR_USER: &str = include_str!("../site/_includes/navbars/user.html");
const SIDEBAR_MARKER: &str = "<!-- NAVBAR_AUTH -->";

const HEADER_GUEST: &str = include_str!("../site/_includes/headers/guest.html");
const HEADER_USER: &str = include_str!("../site/_includes/headers/user.html");
const HEADER_MARKER: &str = "<!--HEADER_AUTH-->";

const PAGER_TPL: &str = include_str!("../site/_includes/pager.html");
pub const PER_PAGE: i64 = 25;
// retrieve current user
pub(crate) fn current_user(session: &Session) -> Option<UserSession> {
    session
        .get::<UserSession>("user")
        .ok()
        .flatten()
        .filter(|u| u.logged_in && u.verified)
}

// render the page, injecting the sidebar and header
pub(crate) fn render_page(
    content: &str,
    viewer: Option<&UserSession>,
    config: &web::Data<SiteConfig>,
) -> HttpResponse {
    let html = inject(content, SIDEBAR_MARKER, &sidebar_fragment(viewer, config));
    let html = inject(&html, HEADER_MARKER, &header_fragment(viewer));
    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(html)
}

/// Render the page flipping tool for the whole web interface
pub(crate) fn render_pager(current: i64, total_items: i64, base_path: &str) -> String {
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

// simple query for getting a new page
#[derive(Deserialize)]
pub struct PageQuery {
    #[serde(default = "one")]
    pub page: i64,
}
fn one() -> i64 {
    1
}
// simple helper for escaping html
pub fn esc(value: &str) -> String {
    html_escape::encode_text(value).into_owned()
}

/// handles the templating for the sidebar, applying the correct role.
/// moderators can see the moderator interface, and admins can see the moderator and admin interface
/// on the navbar.
fn sidebar_fragment(viewer: Option<&UserSession>, config: &SiteConfig) -> String {
    let Some(user) = viewer else {
        return SIDEBAR_GUEST.to_string();
    };

    let mut s = SIDEBAR_USER.to_string();

    s = apply_section(
        s,
        "MODERATOR",
        user.permissions.at_least(Permission::Moderator),
    );
    s = apply_section(s, "ADMIN", user.permissions.at_least(Permission::Admin));

    let bans_on = config.plugins.as_ref().is_some_and(|p| p.bans.enabled);
    let reports_on = config.plugins.as_ref().is_some_and(|p| p.reports.enabled);

    s = apply_section(s, "PLUGIN_BANS", bans_on);
    s = apply_section(s, "PLUGIN_REPORTS", reports_on);

    substitute_name(s, user)
}

/// handles the templating for the header.
/// this mostly just applies a login button for logged in users, regardless of user level, but can
/// be updated to include specific moderator and admin views.
fn header_fragment(viewer: Option<&UserSession>) -> String {
    let Some(user) = viewer else {
        return HEADER_GUEST.to_string();
    };

    let mut s = HEADER_USER.to_string();

    s = apply_section(
        s,
        "MODERATOR",
        user.permissions.at_least(Permission::Moderator),
    );
    s = apply_section(s, "ADMIN", user.permissions.at_least(Permission::Admin));

    substitute_name(s, user)
}

fn substitute_name(s: String, user: &UserSession) -> String {
    s.replace("__FIRST_NAME__", &user.first_name)
        .replace("__LAST_NAME__", &user.last_name)
}

/// This swaps out the <!--NAME_START--> comments and makes their contents visible.
fn apply_section(html: String, name: &str, visible: bool) -> String {
    let start = format!("<!-- {name}_START -->");
    let end = format!("<!-- {name}_END -->");

    if visible {
        return html.replace(&start, "").replace(&end, "");
    }

    // Remove everything between each START/END pair.
    let mut out = String::with_capacity(html.len());
    let mut rest = html.as_str();
    while let Some(i) = rest.find(&start) {
        out.push_str(&rest[..i]);
        let after = &rest[i + start.len()..];
        match after.find(&end) {
            Some(j) => rest = &after[j + end.len()..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn inject(html: &str, marker: &str, fragment: &str) -> String {
    let Some(idx) = html.find(marker) else {
        return html.to_string();
    };
    let mut out = String::with_capacity(html.len() + fragment.len());
    out.push_str(&html[..idx]);
    out.push_str(fragment);
    out.push_str(&html[idx + marker.len()..]);
    out
}
