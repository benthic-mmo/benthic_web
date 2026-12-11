use crate::{
    main_templates::{esc, render_pager},
    plugins::bans::bans_db::{BanRow, HypergridUser},
};

const JEKYLL_PLUGINS_BANS_HYPERGRID: &str = "plugins/bans/hypergrid/index.html";
const PATH_HYPERGRID: &str = "/plugins/bans/hypergrid";
const PATH_BANS_DELETE: &str = "/plugins/bans/delete";

const USER_ROW_TPL: &str = include_str!("../../../site/_includes/plugins/bans/user_ban_row.html");
const IP_ROW_TPL: &str = include_str!("../../../site/_includes/plugins/bans/ip_ban_row.html");
const GRID_ROW_TPL: &str = include_str!("../../../site/_includes/plugins/bans/grid_ban_row.html");
const HARDWARE_ROW_TPL: &str =
    include_str!("../../../site/_includes/plugins/bans/hardware_ban_row.html");
const HYPERGRID_USER_ROW_TPL: &str =
    include_str!("../../../site/_includes/plugins/bans/hypergrid_user_row.html");

/// `sections` is `[user, ip, grid, id0]`, each a `(rows, total)` pair.
pub(crate) fn render_hypergrid_page(
    hypergrid_users: &(Vec<HypergridUser>, i64),
    sections: &[(Vec<BanRow>, i64)],
    page: i64,
) -> Result<String, String> {
    let shell = crate::JekyllAssets::get(JEKYLL_PLUGINS_BANS_HYPERGRID)
        .ok_or_else(|| format!("{JEKYLL_PLUGINS_BANS_HYPERGRID} template missing"))?;

    let hypergrid_user_rows: String = hypergrid_users
        .0
        .iter()
        .map(render_hypergrid_user)
        .collect();

    let user_rows: String = sections[0].0.iter().map(render_user_ban).collect();
    let ip_rows: String = sections[1].0.iter().map(render_ip_ban).collect();
    let grid_rows: String = sections[2].0.iter().map(render_grid_ban).collect();
    let hardware_rows: String = sections[3].0.iter().map(render_hardware_ban).collect();

    let html = String::from_utf8_lossy(&shell.data)
        // Hypergrid connection history.
        .replace("__HYPERGRID_USER_COUNT__", &hypergrid_users.1.to_string())
        .replace("__HYPERGRID_USER_ROWS__", &hypergrid_user_rows)
        // Ban counts.
        .replace("__USER_BAN_COUNT__", &sections[0].1.to_string())
        .replace("__IP_BAN_COUNT__", &sections[1].1.to_string())
        .replace("__GRID_BAN_COUNT__", &sections[2].1.to_string())
        .replace("__HARDWARE_BAN_COUNT__", &sections[3].1.to_string())
        // Ban rows.
        .replace("__BANNED_USER_ROWS__", &user_rows)
        .replace("__BANNED_IP_ROWS__", &ip_rows)
        .replace("__BANNED_GRID_ROWS__", &grid_rows)
        .replace("__BANNED_HARDWARE_ROWS__", &hardware_rows)
        // Pagination.
        .replace(
            "<!--HYPERGRID_USER_PAGER-->",
            &render_pager(page, hypergrid_users.1, PATH_HYPERGRID),
        )
        .replace(
            "<!--USER_BAN_PAGER-->",
            &render_pager(page, sections[0].1, PATH_HYPERGRID),
        )
        .replace(
            "<!--IP_BAN_PAGER-->",
            &render_pager(page, sections[1].1, PATH_HYPERGRID),
        )
        .replace(
            "<!--GRID_BAN_PAGER-->",
            &render_pager(page, sections[2].1, PATH_HYPERGRID),
        )
        .replace(
            "<!--HARDWARE_BAN_PAGER-->",
            &render_pager(page, sections[3].1, PATH_HYPERGRID),
        );

    Ok(html)
}

pub(crate) fn render_hypergrid_user(user: &HypergridUser) -> String {
    HYPERGRID_USER_ROW_TPL
        .replace("__USER_ID__", &esc(&user.user_id))
        .replace("__IP_ADDRESS__", &esc(&user.ip))
        .replace("__ID0__", &esc(&user.id0))
        .replace("__GRID__", &esc(&user.grid))
        .replace("__LAST_ACCESS__", &esc(&user.last_visit))
}

pub(crate) fn render_user_ban(ban: &BanRow) -> String {
    render_ban_row(USER_ROW_TPL, ban, "__USER_ID__", "__USER_NAME__")
}

pub(crate) fn render_ip_ban(ban: &BanRow) -> String {
    render_ban_row(IP_ROW_TPL, ban, "__IP_ADDRESS__", "__IP_ADDRESS__")
}

pub(crate) fn render_grid_ban(ban: &BanRow) -> String {
    render_ban_row(GRID_ROW_TPL, ban, "__GRID_ORIGIN__", "__GRID_NAME__")
}

pub(crate) fn render_hardware_ban(ban: &BanRow) -> String {
    render_ban_row(HARDWARE_ROW_TPL, ban, "__HARDWARE_ID__", "__HARDWARE_ID__")
}

fn render_ban_row(
    template: &str,
    ban: &BanRow,
    value_placeholder: &str,
    display_placeholder: &str,
) -> String {
    let value = esc(&ban.ban_value);

    let reason = ban
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
        .map(esc)
        .unwrap_or_else(|| "No reason provided".into());

    let expires = ban
        .expires_at
        .as_deref()
        .map(esc)
        .unwrap_or_else(|| "Never".into());

    let actions = format!(
        r#"
        <div class="moderation-actions">
            <form action="{action}" method="POST"
                  onsubmit="return confirm('Remove this ban?');">
                <input type="hidden" name="ban_id" value="{ban_id}">
                <input type="hidden" name="ban_type" value="{ban_type}">
                <button type="submit" class="button-danger">
                    Remove Ban
                </button>
            </form>
        </div>
        "#,
        action = PATH_BANS_DELETE,
        ban_id = ban.id,
        ban_type = esc(&ban.ban_type),
    );

    template
        .replace(value_placeholder, &value)
        .replace(display_placeholder, &value)
        .replace("__BAN_ID__", &ban.id.to_string())
        .replace("__BAN_TYPE__", &esc(&ban.ban_type))
        .replace("__BAN_VALUE__", &value)
        .replace("__BAN_REASON__", &reason)
        .replace("__BAN_CREATED__", &ban.created_at)
        .replace("__BAN_EXPIRES__", &expires)
        .replace(
            "__CREATED_BY__",
            &ban.created_by
                .map(|id| id.to_string())
                .unwrap_or_else(|| "Unknown".into()),
        )
        .replace("__ACTIONS__", &actions)
}
