use sqlx::{SqlitePool, prelude::FromRow};

use crate::Permission::{self};
#[derive(Debug, sqlx::FromRow)]
pub struct UserRow {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub password_hash: Option<String>,
    pub verification_token: Option<String>,
    pub verified: i64,
    pub created_at: i64,
    pub verified_at: Option<i64>,
    pub role: i64,
    pub enabled: bool,
    pub approved: bool,
}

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
}

#[derive(Debug, sqlx::FromRow)]
pub struct ModeratorEmailRow {
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub role: i64,
}

pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

impl UserRow {
    pub fn is_verified(&self) -> bool {
        self.verified != 0
    }
}
pub async fn name_taken_by_other(
    pool: &SqlitePool,
    first_name: &str,
    last_name: &str,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT id FROM users
        WHERE first_name = ? COLLATE NOCASE
          AND last_name  = ? COLLATE NOCASE
          AND id != ?
        LIMIT 1
        "#,
    )
    .bind(first_name)
    .bind(last_name)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

pub async fn email_taken_by_other(
    pool: &SqlitePool,
    email: &str,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM users WHERE email = ? COLLATE NOCASE AND id != ? LIMIT 1")
            .bind(email)
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.is_some())
}

pub async fn update_name(
    pool: &SqlitePool,
    user_id: i64,
    first_name: &str,
    last_name: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE users SET first_name = ?, last_name = ? WHERE id = ?")
        .bind(first_name)
        .bind(last_name)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_pending_email(
    pool: &SqlitePool,
    user_id: i64,
    new_email: &str,
    token: &str,
) -> Result<bool, sqlx::Error> {
    let result =
        sqlx::query("UPDATE users SET pending_email = ?, verification_token = ? WHERE id = ?")
            .bind(new_email)
            .bind(token)
            .bind(user_id)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn update_password(
    pool: &SqlitePool,
    user_id: i64,
    password_hash: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(password_hash)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn commit_email_change(
    pool: &SqlitePool,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT pending_email FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;

    let Some((Some(new_email),)) = row else {
        return Ok(None);
    };

    sqlx::query(
        r#"
        UPDATE users
        SET email              = ?,
            pending_email      = NULL,
            verification_token = NULL
        WHERE id = ?
        "#,
    )
    .bind(&new_email)
    .bind(user_id)
    .execute(pool)
    .await?;

    Ok(Some(new_email))
}

pub async fn delete_user(pool: &SqlitePool, user_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn find_by_username(
    pool: &SqlitePool,
    first_name: &str,
    last_name: &str,
) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>(
        r#"
        SELECT * FROM users
        WHERE first_name = ? COLLATE NOCASE
          AND last_name  = ? COLLATE NOCASE
        LIMIT 1
        "#,
    )
    .bind(first_name)
    .bind(last_name)
    .fetch_optional(pool)
    .await
}

pub async fn set_last_login(pool: &SqlitePool, user_id: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE users SET last_login = unixepoch() WHERE id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn find_by_token(pool: &SqlitePool, token: &str) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE verification_token = ?")
        .bind(token)
        .fetch_optional(pool)
        .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertOutcome {
    Created(i64),
    Refreshed(i64),
    EmailTaken,
    UsernameTaken,
}

pub async fn upsert_pending_user(
    pool: &SqlitePool,
    first_name: &str,
    last_name: &str,
    email: &str,
    token: &str,
    role: i64,
) -> Result<UpsertOutcome, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let existing: Option<(i64, i64)> =
        sqlx::query_as("SELECT id, verified FROM users WHERE email = ?")
            .bind(email)
            .fetch_optional(&mut *tx)
            .await?;

    if let Some((id, verified)) = existing {
        if verified != 0 {
            tx.rollback().await?;
            return Ok(UpsertOutcome::EmailTaken);
        }
        sqlx::query("UPDATE users SET verification_token = ? WHERE id = ? AND verified = 0")
            .bind(token)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(UpsertOutcome::Refreshed(id));
    }

    let name_taken: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT id FROM users
        WHERE first_name = ? COLLATE NOCASE
          AND last_name  = ? COLLATE NOCASE
        LIMIT 1
        "#,
    )
    .bind(first_name)
    .bind(last_name)
    .fetch_optional(&mut *tx)
    .await?;

    if name_taken.is_some() {
        tx.rollback().await?;
        return Ok(UpsertOutcome::UsernameTaken);
    }

    let result = sqlx::query(
        r#"
        INSERT INTO users
            (first_name, last_name, email, password_hash, verification_token, verified, role, approved)
        VALUES (?, ?, ?, NULL, ?, 0, ?, 1)
        "#,
    )
    .bind(first_name)
    .bind(last_name)
    .bind(email)
    .bind(token)
    .bind(role)
    .execute(&mut *tx)
    .await?;

    let id = result.last_insert_rowid();
    tx.commit().await?;
    Ok(UpsertOutcome::Created(id))
}

pub async fn set_verification_token(
    pool: &SqlitePool,
    user_id: i64,
    token: &str,
) -> Result<bool, sqlx::Error> {
    let result =
        sqlx::query("UPDATE users SET verification_token = ? WHERE id = ? AND verified = 0")
            .bind(token)
            .bind(user_id)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn verify_user_and_set_password(
    pool: &SqlitePool,
    user_id: i64,
    password_hash: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        r#"
        UPDATE users
        SET password_hash      = ?,
            verified           = 1,
            verified_at        = unixepoch(),
            verification_token = NULL
        WHERE id = ?
        "#,
    )
    .bind(password_hash)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_verification_token_any(
    pool: &SqlitePool,
    user_id: i64,
    token: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE users SET verification_token = ? WHERE id = ?")
        .bind(token)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_password_by_token(
    pool: &SqlitePool,
    user_id: i64,
    password_hash: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        r#"
        UPDATE users
        SET password_hash      = ?,
            verification_token = NULL
        WHERE id = ?
        "#,
    )
    .bind(password_hash)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub async fn set_role(pool: &SqlitePool, user_id: i64, role: i64) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE users SET role = ? WHERE id = ?")
        .bind(role)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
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

pub async fn find_by_id(pool: &SqlitePool, user_id: i64) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

pub async fn list_users_page(
    pool: &SqlitePool,
    page: i64,
    per_page: i64,
) -> Result<Page<AdminUserRow>, sqlx::Error> {
    let page = page.max(1);
    let per_page = per_page.max(1);
    let offset = (page - 1) * per_page;

    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE verified = 1")
        .fetch_one(pool)
        .await?;

    let items = sqlx::query_as::<_, AdminUserRow>(
        r#"
        SELECT id, first_name, last_name, email, role, created_at, last_login, reason, enabled, approved, mark_for_deletion
        FROM users
        WHERE verified = 1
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

    Ok(Page {
        items,
        total,
        page,
        per_page,
    })
}

pub async fn list_pending_for_admin(pool: &SqlitePool) -> Result<Vec<AdminUserRow>, sqlx::Error> {
    sqlx::query_as::<_, AdminUserRow>(
        r#"
        SELECT id, first_name, last_name, email, role, created_at, last_login, reason, enabled, approved
        FROM users
        WHERE approved = 0 OR (approved = 1 AND verified = 0)
        ORDER BY created_at ASC
        "#,
    )
    .fetch_all(pool)
    .await
}

pub async fn insert_access_request(
    pool: &SqlitePool,
    first_name: &str,
    last_name: &str,
    email: &str,
    reason: &str,
    role: i64,
) -> Result<UpsertOutcome, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let existing: Option<(i64, i64)> =
        sqlx::query_as("SELECT id, verified FROM users WHERE email = ? COLLATE NOCASE")
            .bind(email)
            .fetch_optional(&mut *tx)
            .await?;

    if let Some((id, verified)) = existing {
        if verified != 0 {
            tx.rollback().await?;
            return Ok(UpsertOutcome::EmailTaken);
        }
        sqlx::query("UPDATE users SET reason = ? WHERE id = ? AND verified = 0")
            .bind(reason)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(UpsertOutcome::Refreshed(id));
    }

    let name_taken: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT id FROM users
        WHERE first_name = ? COLLATE NOCASE
          AND last_name  = ? COLLATE NOCASE
        LIMIT 1
        "#,
    )
    .bind(first_name)
    .bind(last_name)
    .fetch_optional(&mut *tx)
    .await?;

    if name_taken.is_some() {
        tx.rollback().await?;
        return Ok(UpsertOutcome::UsernameTaken);
    }

    let result = sqlx::query(
        r#"
    INSERT INTO users
        (first_name, last_name, email, reason,
         password_hash, verification_token, verified, role, approved)
    VALUES (?, ?, ?, ?, NULL, NULL, 0, ?, 0)
    "#,
    )
    .bind(first_name)
    .bind(last_name)
    .bind(email)
    .bind(reason)
    .bind(role)
    .execute(&mut *tx)
    .await?;

    let id = result.last_insert_rowid();
    tx.commit().await?;
    Ok(UpsertOutcome::Created(id))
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
        SELECT first_name, last_name, email, role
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

pub async fn set_grid_link(
    pool: &SqlitePool,
    user_id: i64,
    principal_id: &str,
    first_name: &str,
    last_name: &str,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        r#"
        UPDATE users
        SET grid_principal_id = ?1,
            grid_first_name   = ?2,
            grid_last_name    = ?3,
            grid_linked       = 1
        WHERE id = ?4
          AND grid_linked = 0
        "#,
    )
    .bind(principal_id)
    .bind(first_name)
    .bind(last_name)
    .bind(user_id)
    .execute(pool)
    .await?;

    Ok(res.rows_affected() == 1)
}

pub async fn get_grid_principal_id(
    pool: &SqlitePool,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as(
        r#"
        SELECT grid_principal_id
        FROM users
        WHERE id = ?1
          AND grid_linked = 1
          AND grid_principal_id IS NOT NULL
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|(pid,)| pid))
}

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

pub async fn is_email_banned(pool: &SqlitePool, email: &str) -> Result<bool, sqlx::Error> {
    let email = email.trim();

    let Some((_, domain)) = email.rsplit_once('@') else {
        return Ok(false);
    };

    let banned: bool = sqlx::query_scalar(
        "
        SELECT EXISTS (
            SELECT 1
            FROM email_bans
            WHERE email = ? COLLATE NOCASE
              AND (expires_at IS NULL OR expires_at > CURRENT_TIMESTAMP)

            UNION ALL

            SELECT 1
            FROM email_domain_bans
            WHERE domain = ? COLLATE NOCASE
              AND (expires_at IS NULL OR expires_at > CURRENT_TIMESTAMP)
        )
        ",
    )
    .bind(email)
    .bind(domain)
    .fetch_one(pool)
    .await?;

    Ok(banned)
}
