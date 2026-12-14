use crate::main_templates::esc;
use crate::routes::moderation::users_db::AdminUserRow;
use crate::routes::routes_db::Page;
use crate::{Permission, UserSession, main_templates::render_pager};

const USER_ROW_TPL: &str = include_str!("../../../site/_includes/moderation/rows/user_row.html");
const USER_ACTIONS_TPL: &str =
    include_str!("../../../site/_includes/moderation/actions/user_actions.html");
const PENDING_ROW_TPL: &str =
    include_str!("../../../site/_includes/moderation/rows/pending_user_row.html");
const PENDING_PANEL_TPL: &str =
    include_str!("../../../site/_includes/moderation/panels/pending_requests.html");
const GRID_LINKED_TPL: &str =
    include_str!("../../../site/_includes/moderation/rows/grid_linked.html");
const GRID_UNLINKED_TPL: &str =
    include_str!("../../../site/_includes/moderation/rows/grid_unlinked.html");

const JEKYLL_MODERATION_USERS: &str = "moderation/users/index.html";

pub(crate) const PATH_USERS: &str = "/moderation/users";

pub(crate) fn render_users_page(
    users_page: &Page<AdminUserRow>,
    pending: &[AdminUserRow],
    show_pending: bool,
    viewer: &UserSession,
    now: i64,
) -> Result<String, String> {
    let shell = crate::JekyllAssets::get(JEKYLL_MODERATION_USERS)
        .ok_or_else(|| format!("{JEKYLL_MODERATION_USERS} missing"))?;

    let user_rows: String = users_page
        .items
        .iter()
        .map(|u| render_user_row(u, viewer, now))
        .collect();

    let pending_rows: String = pending
        .iter()
        .map(|u| render_pending_row(u, viewer))
        .collect();

    let pending_panel = if show_pending {
        PENDING_PANEL_TPL
            .replace("__PENDING_COUNT__", &pending.len().to_string())
            .replace("__PENDING_ROWS__", &pending_rows)
    } else {
        String::new()
    };

    Ok(String::from_utf8_lossy(&shell.data)
        .replace("__USER_COUNT__", &users_page.total.to_string())
        .replace("__USER_ROWS__", &user_rows)
        .replace("<!--PENDING_REQUESTS-->", &pending_panel)
        .replace(
            "<!--USER_PAGER-->",
            &render_pager(users_page.page, users_page.total, PATH_USERS),
        ))
}

fn render_user_row(u: &AdminUserRow, viewer: &UserSession, now: i64) -> String {
    let full_name = format!("{} {}", u.first_name, u.last_name);

    let (sel_admin, sel_mod, sel_user) = match Permission::from_db(u.role) {
        Permission::Admin => (" selected", "", ""),
        Permission::Moderator => ("", " selected", ""),
        Permission::User => ("", "", " selected"),
    };

    let pending_deletion = u.mark_for_deletion.is_some();

    let row_class = if pending_deletion {
        "is-pending-deletion"
    } else {
        ""
    };

    let deletion_badge = if pending_deletion {
        r#"<span class="badge badge-warning">pending deletion</span>"#
    } else {
        ""
    };

    let (grid_badge, grid_panel): (&'static str, String) = if u.grid_linked {
        let gfirst = u.grid_first_name.as_deref().unwrap_or("");
        let glast = u.grid_last_name.as_deref().unwrap_or("");
        let principal = u.grid_principal_id.as_deref().unwrap_or("(unknown)");

        let badge = r#"<span class="badge badge-grid">grid</span>"#;

        let panel = GRID_LINKED_TPL
            .replace("__GRID_FIRST__", &esc(gfirst))
            .replace("__GRID_LAST__", &esc(glast))
            .replace("__GRID_PRINCIPAL__", &esc(principal));

        (badge, panel)
    } else {
        let panel = GRID_UNLINKED_TPL.replace("__USER_ID__", &u.id.to_string());
        ("", panel)
    };

    let (enabled_toggle, enabled_label, enabled_class, login_confirm) = if u.enabled {
        (
            "0",
            "Disable Login",
            "danger",
            r#"onsubmit="return confirm('Disable login for this user? Password is kept; login is blocked until re-enabled.');""#,
        )
    } else {
        ("1", "Enable Login", "success", "")
    };

    let login_badge = if u.enabled {
        ""
    } else {
        r#"<span class="badge badge-danger">disabled</span>"#
    };

    let actions = if pending_deletion || !can_moderate(viewer, u.role, u.id) {
        String::new()
    } else {
        USER_ACTIONS_TPL
            .replace("__USER_ID__", &u.id.to_string())
            .replace("__USER_NAME__", &esc(&full_name))
            .replace("__USER_EMAIL__", &esc(&u.email))
            .replace("__ROLE_ADMIN_SEL__", sel_admin)
            .replace("__ROLE_MOD_SEL__", sel_mod)
            .replace("__ROLE_USER_SEL__", sel_user)
            .replace("__ENABLED_TOGGLE__", enabled_toggle)
            .replace("__ENABLED_LABEL__", enabled_label)
            .replace("__ENABLED_CLASS__", enabled_class)
            .replace("__LOGIN_CONFIRM__", login_confirm)
    };

    USER_ROW_TPL
        .replace("__USER_ID__", &u.id.to_string())
        .replace("__USER_NAME__", &esc(&full_name))
        .replace("__USER_EMAIL__", &esc(&u.email))
        .replace("__USER_ROLE__", role_name(u.role))
        .replace("__LOGIN_CLASS__", login_class(u.last_login, now))
        .replace("__LAST_LOGIN__", &fmt_ts(u.last_login))
        .replace("__CREATED_AT__", &fmt_ts(Some(u.created_at)))
        .replace("__LOGIN_BADGE__", login_badge)
        .replace("__DELETION_BADGE__", deletion_badge)
        .replace("__GRID_BADGE__", grid_badge)
        .replace("__GRID_PANEL__", &grid_panel)
        .replace("__ROW_CLASS__", row_class)
        .replace("__ACTIONS__", &actions)
}

fn render_pending_row(u: &AdminUserRow, viewer: &UserSession) -> String {
    let full_name = format!("{} {}", u.first_name, u.last_name);
    let requested = fmt_ts(Some(u.created_at));

    let reason_html = match u.reason.as_deref() {
        Some(r) if !r.trim().is_empty() => {
            format!(r#"<p class="muted">"{}"</p>"#, esc(r))
        }
        _ => String::new(),
    };

    let (status_label, status_class) = if u.approved {
        ("awaiting email", "muted")
    } else {
        ("awaiting approval", "warning")
    };

    let can_act = can_moderate(viewer, u.role, u.id);

    let approve_hidden = if can_act && !u.approved { "" } else { "hidden" };
    let reject_hidden = if can_act { "" } else { "hidden" };
    let approved_label_hidden = if u.approved { "" } else { "hidden" };
    let resend_hidden = if can_act && u.approved { "" } else { "hidden" };

    PENDING_ROW_TPL
        .replace("__USER_ID__", &u.id.to_string())
        .replace("__USER_NAME__", &esc(&full_name))
        .replace("__USER_EMAIL__", &esc(&u.email))
        .replace("__REQUESTED_AT__", &requested)
        .replace("__REQUEST_REASON__", &reason_html)
        .replace("__STATUS_LABEL__", status_label)
        .replace("__STATUS_CLASS__", status_class)
        .replace("__APPROVE_HIDDEN__", approve_hidden)
        .replace("__REJECT_HIDDEN__", reject_hidden)
        .replace("__RESEND_HIDDEN__", resend_hidden)
        .replace("__APPROVED_LABEL_HIDDEN__", approved_label_hidden)
}

fn role_name(role: i64) -> &'static str {
    match Permission::from_db(role) {
        Permission::Admin => "Admin",
        Permission::Moderator => "Moderator",
        Permission::User => "User",
    }
}

fn login_class(last_login: Option<i64>, now: i64) -> &'static str {
    let Some(ts) = last_login else {
        return "login-never";
    };
    let days = (now - ts) / 86_400;
    match days {
        d if d < 7 => "login-fresh",
        d if d < 30 => "login-warm",
        d if d < 90 => "login-stale",
        _ => "login-cold",
    }
}

fn fmt_ts(ts: Option<i64>) -> String {
    match ts {
        Some(v) => chrono::DateTime::from_timestamp(v, 0)
            .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|| "—".into()),
        None => "—".into(),
    }
}

/// Whether `actor` may act on a user with `target_role` / `target_id`.
pub(crate) fn can_moderate(actor: &UserSession, target_role: i64, target_id: i64) -> bool {
    if actor.id == target_id {
        return false;
    }

    match actor.permissions {
        Permission::Admin => true,
        Permission::Moderator => Permission::from_db(target_role) == Permission::User,
        Permission::User => false,
    }
}
