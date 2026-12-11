use sqlx::{SqlitePool, prelude::FromRow};
#[derive(Debug, FromRow)]
pub struct EmailBanRow {
    pub id: i64,
    pub value: String,
    pub reason: Option<String>,
    pub created_by: Option<i64>,
    pub created_at: String,
    pub expires_at: Option<String>,
}
pub async fn list_email_bans_page(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
) -> Result<(Vec<EmailBanRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_bans")
        .fetch_one(pool)
        .await?;

    let offset = (page.max(1) - 1) * per_page;

    let rows = sqlx::query_as::<_, EmailBanRow>(
        "
        SELECT
            id,
            email AS value,
            reason,
            created_by,
            created_at,
            expires_at
        FROM email_bans
        ORDER BY created_at DESC, id DESC
        LIMIT ? OFFSET ?
        ",
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    Ok((rows, total))
}

pub async fn list_email_domain_bans_page(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
) -> Result<(Vec<EmailBanRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_domain_bans")
        .fetch_one(pool)
        .await?;

    let offset = (page.max(1) - 1) * per_page;

    let rows = sqlx::query_as::<_, EmailBanRow>(
        "
        SELECT
            id,
            domain AS value,
            reason,
            created_by,
            created_at,
            expires_at
        FROM email_domain_bans
        ORDER BY created_at DESC, id DESC
        LIMIT ? OFFSET ?
        ",
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    Ok((rows, total))
}
pub async fn create_email_ban(
    pool: &SqlitePool,
    email: &str,
    reason: Option<&str>,
    created_by: Option<i64>,
    expires_at: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "
        INSERT INTO email_bans (
            email,
            reason,
            created_by,
            expires_at
        )
        VALUES (?, ?, ?, ?)
        ",
    )
    .bind(email)
    .bind(reason)
    .bind(created_by)
    .bind(expires_at)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn create_email_domain_ban(
    pool: &SqlitePool,
    domain: &str,
    reason: Option<&str>,
    created_by: Option<i64>,
    expires_at: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "
        INSERT INTO email_domain_bans (
            domain,
            reason,
            created_by,
            expires_at
        )
        VALUES (?, ?, ?, ?)
        ",
    )
    .bind(domain)
    .bind(reason)
    .bind(created_by)
    .bind(expires_at)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn delete_email_ban(pool: &SqlitePool, ban_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM email_bans WHERE id = ?")
        .bind(ban_id)
        .execute(pool)
        .await?;

    Ok(result.rows_affected() == 1)
}

pub async fn delete_email_domain_ban(pool: &SqlitePool, ban_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM email_domain_bans WHERE id = ?")
        .bind(ban_id)
        .execute(pool)
        .await?;

    Ok(result.rows_affected() == 1)
}
