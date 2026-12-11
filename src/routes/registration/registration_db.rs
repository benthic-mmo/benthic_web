use sqlx::SqlitePool;

use crate::routes::routes_db::UpsertOutcome;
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
