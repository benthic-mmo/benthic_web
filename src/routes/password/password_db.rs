use sqlx::SqlitePool;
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
