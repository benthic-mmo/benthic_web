use sqlx::SqlitePool;

#[derive(Debug, sqlx::FromRow)]
pub struct UserRow {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub password_hash: Option<String>,
    pub verified: i64,
    pub role: i64,
    pub enabled: bool,
    pub grid_principal_id: Option<String>,
    pub grid_first_name: Option<String>,
    pub grid_last_name: Option<String>,
    pub grid_linked: bool,
}

impl UserRow {
    pub fn is_verified(&self) -> bool {
        self.verified != 0
    }
}

pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertOutcome {
    Created(i64),
    Refreshed(i64),
    EmailTaken,
    UsernameTaken,
}

pub async fn find_by_email(pool: &SqlitePool, email: &str) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>(
        r#"
        SELECT id, first_name, last_name, email, password_hash, verified, role, enabled,
               grid_principal_id, grid_first_name, grid_last_name, grid_linked
        FROM users
        WHERE email = ? COLLATE NOCASE
        LIMIT 1
        "#,
    )
    .bind(email)
    .fetch_optional(pool)
    .await
}

pub async fn find_by_username(
    pool: &SqlitePool,
    first_name: &str,
    last_name: &str,
) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>(
        r#"
        SELECT id, first_name, last_name, email, password_hash, verified, role, enabled,
               grid_principal_id, grid_first_name, grid_last_name, grid_linked
        FROM users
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

pub async fn find_by_token(pool: &SqlitePool, token: &str) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>(
        r#"
        SELECT id, first_name, last_name, email, password_hash, verified, role, enabled,
               grid_principal_id, grid_first_name, grid_last_name, grid_linked
        FROM users
        WHERE verification_token = ?
        "#,
    )
    .bind(token)
    .fetch_optional(pool)
    .await
}

pub async fn find_by_id(pool: &SqlitePool, user_id: i64) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as::<_, UserRow>(
        r#"
        SELECT id, first_name, last_name, email, password_hash, verified, role, enabled,
               grid_principal_id, grid_first_name, grid_last_name, grid_linked
        FROM users
        WHERE id = ?
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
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
