use sqlx::SqlitePool;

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

pub(crate) async fn mark_for_deletion(
    pool: &SqlitePool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE users
         SET enabled = 0,
             mark_for_deletion = unixepoch()
         WHERE id = ?",
    )
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}
