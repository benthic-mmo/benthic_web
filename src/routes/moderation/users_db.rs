use crate::{Permission, routes::routes_db::UpsertOutcome};
use sqlx::SqlitePool;

use crate::routes::routes_db::Page;

#[derive(Debug, sqlx::FromRow)]
pub struct AdminUserRow {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub role: i64,
    pub created_at: i64,
    pub last_login: Option<i64>,
    pub reason: Option<String>,
    pub enabled: bool,
    pub approved: bool,
    pub mark_for_deletion: Option<i64>,
    pub grid_principal_id: Option<String>,
    pub grid_first_name: Option<String>,
    pub grid_last_name: Option<String>,
    pub grid_linked: bool,
}

#[derive(Debug, sqlx::FromRow)]
pub struct ModeratorEmailRow {
    pub first_name: String,
    pub email: String,
}

pub async fn delete_user(pool: &SqlitePool, user_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn mark_user_for_deletion(pool: &SqlitePool, user_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE users
         SET mark_for_deletion = unixepoch(),
             enabled = 0
         WHERE id = ?",
    )
    .bind(user_id)
    .execute(pool)
    .await?;

    Ok(result.rows_affected() == 1)
}

pub async fn list_users_page(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
) -> Result<Page<AdminUserRow>, sqlx::Error> {
    let page = page.max(1);
    let per_page = per_page.max(1);
    let offset = (page - 1) * per_page;

    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE verified = 1 OR grid_linked = 1")
            .fetch_one(pool)
            .await?;

    let items = sqlx::query_as::<_, AdminUserRow>(
        r#"
        SELECT id, first_name, last_name, email, role, created_at, last_login,
               reason, enabled, approved, mark_for_deletion,
               grid_principal_id, grid_first_name, grid_last_name, grid_linked
        FROM users
        WHERE verified = 1 OR grid_linked = 1
        ORDER BY last_name COLLATE NOCASE,
                 first_name COLLATE NOCASE,
                 id
        LIMIT ? OFFSET ?
        "#,
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;

    Ok(Page { items, total, page })
}

pub async fn list_pending_for_admin(pool: &SqlitePool) -> Result<Vec<AdminUserRow>, sqlx::Error> {
    sqlx::query_as::<_, AdminUserRow>(
        r#"
        SELECT id, first_name, last_name, email, role, created_at, last_login,
               reason, enabled, approved, mark_for_deletion,
               grid_principal_id, grid_first_name, grid_last_name, grid_linked
        FROM users
        WHERE (approved = 0 OR (approved = 1 AND verified = 0))
          AND grid_linked = 0
        ORDER BY created_at ASC
        "#,
    )
    .fetch_all(pool)
    .await
}

pub async fn approve_pending_user(
    pool: &SqlitePool,
    user_id: i64,
    token: &str,
) -> Result<Option<(String, String)>, sqlx::Error> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT email, first_name FROM users WHERE id = ? AND approved = 0")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;

    let Some((email, first_name)) = row else {
        return Ok(None);
    };

    sqlx::query(
        "UPDATE users SET verification_token = ?, approved = 1 WHERE id = ? AND approved = 0",
    )
    .bind(token)
    .bind(user_id)
    .execute(pool)
    .await?;

    Ok(Some((email, first_name)))
}

pub async fn set_enabled(
    pool: &SqlitePool,
    user_id: i64,
    enabled: bool,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE users SET enabled = ? WHERE id = ?")
        .bind(if enabled { 1 } else { 0 })
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn get_moderators_and_admin_emails(
    pool: &SqlitePool,
) -> Result<Vec<ModeratorEmailRow>, sqlx::Error> {
    sqlx::query_as(
        r#"
        SELECT first_name, email
        FROM users
        WHERE role IN (?, ?)
        ORDER BY role ASC, email ASC
        "#,
    )
    .bind(Permission::Admin as i64)
    .bind(Permission::Moderator as i64)
    .fetch_all(pool)
    .await
}

pub async fn force_password_reset(
    pool: &SqlitePool,
    user_id: i64,
    token: &str,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as("SELECT email FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    let Some((email,)) = row else {
        return Ok(None);
    };

    sqlx::query(
        r#"
        UPDATE users
        SET password_hash      = NULL,
            verification_token = ?
        WHERE id = ?
        "#,
    )
    .bind(token)
    .bind(user_id)
    .execute(pool)
    .await?;

    Ok(Some(email))
}

pub async fn set_role(pool: &SqlitePool, user_id: i64, role: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE users SET role = ? WHERE id = ?")
        .bind(role)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn update_pending_confirmation_token(
    pool: &SqlitePool,
    user_id: i64,
    token: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        r#"
        UPDATE users
        SET verification_token = ?
        WHERE id = ?
          AND approved = 1
          AND verified = 0
        "#,
    )
    .bind(token)
    .bind(user_id)
    .execute(pool)
    .await?;

    Ok(result.rows_affected() == 1)
}
