use sqlx::{FromRow, SqlitePool};

#[derive(Debug, FromRow)]
pub struct UserRow {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub password_hash: Option<String>,
    pub verification_token: Option<String>,
    pub verified: bool,
    pub created_at: i64,
    pub verified_at: Option<i64>,
}

pub async fn insert_pending_user(
    pool: &SqlitePool,
    first_name: &str,
    last_name: &str,
    email: &str,
    password_hash: &str,
    token: &str,
) -> Result<i64, sqlx::Error> {
    let row: (i64,) = sqlx::query_as(
        r#"
        INSERT INTO users (first_name, last_name, email, password_hash, verification_token, verified)
        VALUES (?, ?, ?, ?, ?, 0)
        RETURNING id
        "#
    )
    .bind(first_name)
    .bind(last_name)
    .bind(email)
    .bind(password_hash)
    .bind(token)
    .fetch_one(pool)
    .await?;

    Ok(row.0)
}

pub async fn find_by_email(pool: &SqlitePool, email: &str) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE email = ?")
        .bind(email)
        .fetch_optional(pool)
        .await
}

pub async fn find_by_token(pool: &SqlitePool, token: &str) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE verification_token = ?")
        .bind(token)
        .fetch_optional(pool)
        .await
}

pub async fn mark_verified(pool: &SqlitePool, user_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        UPDATE users
        SET verified = 1,
            verified_at = datetime('now'),
            verification_token = NULL
        WHERE id = ?
        "#,
    )
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}
