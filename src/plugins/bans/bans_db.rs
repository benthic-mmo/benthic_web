use sqlx::FromRow;
use sqlx::SqlitePool;

#[derive(Debug, FromRow)]
pub struct HypergridUser {
    pub user_id: String,
    pub user_name: String,
    pub ip: String,
    pub id0: String,
    pub grid: String,
    pub first_visit: String,
    pub last_visit: String,
    pub visit_count: i64,
}

#[derive(Debug, FromRow)]
pub struct BanRow {
    pub id: i64,
    pub ban_type: String,
    pub ban_value: String,
    pub reason: Option<String>,
    pub created_by: Option<i64>,
    pub created_at: String,
    pub expires_at: Option<String>,
}

pub async fn create_ban(
    pool: &SqlitePool,
    ban_type: &str,
    value: &str,
    reason: Option<&str>,
    created_by: Option<i64>,
    expires_at: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "
        INSERT INTO access_bans (
            ban_type,
            ban_value,
            reason,
            created_by,
            expires_at
        )
        VALUES (?, ?, ?, ?, ?)
        ",
    )
    .bind(ban_type)
    .bind(value)
    .bind(reason)
    .bind(created_by)
    .bind(expires_at)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn list_bans_page(
    pool: &SqlitePool,
    ban_type: &str,
    page: i64,
    per_page: i64,
) -> Result<(Vec<BanRow>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar(
        "
        SELECT COUNT(*)
        FROM access_bans
        WHERE ban_type = ?
        ",
    )
    .bind(ban_type)
    .fetch_one(pool)
    .await?;

    let offset = (page.max(1) - 1) * per_page;

    let rows = sqlx::query_as::<_, BanRow>(
        "
        SELECT
            id,
            ban_type,
            ban_value,
            reason,
            created_by,
            created_at,
            expires_at
        FROM access_bans
        WHERE ban_type = ?
        ORDER BY created_at DESC
        LIMIT ? OFFSET ?
        ",
    )
    .bind(ban_type)
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    Ok((rows, total))
}

pub async fn delete_ban(pool: &SqlitePool, ban_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM access_bans WHERE id = ?")
        .bind(ban_id)
        .execute(pool)
        .await?;

    Ok(result.rows_affected() == 1)
}

pub async fn list_hypergrid_users_page(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
) -> Result<(Vec<HypergridUser>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_log")
        .fetch_one(pool)
        .await?;

    let offset = (page.max(1) - 1) * per_page;
    let users = sqlx::query_as::<_, HypergridUser>(
        "
    SELECT
        user_id,
        user_name,
        ip,
        id0,
        grid,
        first_visit,
        last_visit,
        visit_count
    FROM user_log
    ORDER BY last_visit DESC
    LIMIT ? OFFSET ?
    ",
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    Ok((users, total))
}
