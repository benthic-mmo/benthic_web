use crate::{
    main_templates::{esc, render_pager},
    routes::moderation::email_db::EmailBanRow,
};

const JEKYLL_MODERATION_EMAIL: &str = "moderation/mail/index.html";
const EMAIL_DOMAIN_ROW_TPL: &str =
    include_str!("../../../site/_includes/moderation/rows/email_domain_ban_row.html");
const EMAIL_ROW_TPL: &str =
    include_str!("../../../site/_includes/moderation/rows/email_ban_row.html");

pub(crate) const PATH_EMAIL: &str = "/moderation/email";

pub(crate) fn render_email_page(
    domain_bans: &(Vec<EmailBanRow>, i64),
    email_bans: &(Vec<EmailBanRow>, i64),
    page: i64,
) -> Result<String, String> {
    let shell = crate::JekyllAssets::get(JEKYLL_MODERATION_EMAIL)
        .ok_or_else(|| format!("{JEKYLL_MODERATION_EMAIL} template missing"))?;

    let domain_rows: String = domain_bans.0.iter().map(render_email_domain_ban).collect();
    let email_rows: String = email_bans.0.iter().map(render_email_ban).collect();

    Ok(String::from_utf8_lossy(&shell.data)
        .replace("__EMAIL_DOMAIN_BAN_COUNT__", &domain_bans.1.to_string())
        .replace("__EMAIL_BAN_COUNT__", &email_bans.1.to_string())
        .replace("__BANNED_EMAIL_DOMAIN_ROWS__", &domain_rows)
        .replace("__BANNED_EMAIL_ROWS__", &email_rows)
        .replace(
            "<!--EMAIL_DOMAIN_BAN_PAGER-->",
            &render_pager(page, domain_bans.1, PATH_EMAIL),
        )
        .replace(
            "<!--EMAIL_BAN_PAGER-->",
            &render_pager(page, email_bans.1, PATH_EMAIL),
        ))
}

fn render_email_ban(ban: &EmailBanRow) -> String {
    render_email_ban_row(EMAIL_ROW_TPL, ban, "__EMAIL_ADDRESS__", "email")
}

fn render_email_domain_ban(ban: &EmailBanRow) -> String {
    render_email_ban_row(
        EMAIL_DOMAIN_ROW_TPL,
        ban,
        "__EMAIL_DOMAIN__",
        "email_domain",
    )
}

fn render_email_ban_row(
    template: &str,
    ban: &EmailBanRow,
    value_placeholder: &str,
    ban_type: &str,
) -> String {
    let value = esc(&ban.value);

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
            <form action="/moderation/email/bans/delete" method="POST"
                  onsubmit="return confirm('Remove this ban?');">
                <input type="hidden" name="ban_id" value="{ban_id}">
                <input type="hidden" name="ban_type" value="{ban_type}">
                <button type="submit" class="button-danger">
                    Remove Ban
                </button>
            </form>
        </div>
        "#,
        ban_id = ban.id,
        ban_type = esc(ban_type),
    );

    template
        .replace(value_placeholder, &value)
        .replace("__BAN_ID__", &ban.id.to_string())
        .replace("__BAN_TYPE__", &esc(ban_type))
        .replace("__BAN_VALUE__", &value)
        .replace("__BAN_REASON__", &reason)
        .replace("__BAN_CREATED__", &esc(&ban.created_at))
        .replace("__BAN_EXPIRES__", &expires)
        .replace(
            "__CREATED_BY__",
            &ban.created_by
                .map(|id| id.to_string())
                .unwrap_or_else(|| "Unknown".into()),
        )
        .replace("__ACTIONS__", &actions)
}
