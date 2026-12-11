use sqlx::SqlitePool;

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
