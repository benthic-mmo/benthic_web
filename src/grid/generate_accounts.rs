use anyhow::{Context, Result};
use sqlx::{
    SqlitePool,
    mysql::{MySqlConnectOptions, MySqlPoolOptions},
};

use crate::{
    Permission, SimDatabase, SiteConfig,
    routes::email::{
        ChallengeEmailType::{self},
        send_challenge_email,
    },
};

#[derive(Debug, Default)]
pub struct UserImportStats {
    pub imported: usize,
    pub skipped: usize,
    pub emails_sent: usize,
    pub email_failures: usize,
}

#[derive(Debug, sqlx::FromRow)]
struct OpenSimUser {
    #[sqlx(rename = "FirstName")]
    first_name: String,
    #[sqlx(rename = "LastName")]
    last_name: String,
    #[sqlx(rename = "Email")]
    email: Option<String>,
}

/// this retrieves all users from the opensim db.
/// this fetches their first name, last name and email, registers them with the web db, and tells
/// them to update their password.
pub async fn import_opensim_users(
    opensim_db: &SimDatabase,
    site_pool: &SqlitePool,
    cfg: &SiteConfig,
    token_key: &str,
) -> Result<UserImportStats> {
    let options = MySqlConnectOptions::new()
        .host(&opensim_db.url)
        .port(opensim_db.port)
        .username(&opensim_db.username)
        .password(&opensim_db.password)
        .database("opensim");

    let opensim_pool = MySqlPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .context("Failed to connect to OpenSim database")?;

    let users = sqlx::query_as::<_, OpenSimUser>(
        r#"
        SELECT FirstName, LastName, Email
        FROM UserAccounts
        WHERE Email IS NOT NULL
          AND TRIM(Email) <> ''
        "#,
    )
    .fetch_all(&opensim_pool)
    .await
    .context("Failed to retrieve OpenSim users")?;

    let mut stats = UserImportStats::default();

    for user in users {
        let first_name = user.first_name.trim();
        let last_name = user.last_name.trim();
        let email = user.email.as_deref().unwrap_or_default().trim();

        if first_name.is_empty() || last_name.is_empty() || email.is_empty() {
            stats.skipped += 1;
            continue;
        }

        let mut tx = site_pool.begin().await?;

        let exists: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1 FROM users
                WHERE email = ? COLLATE NOCASE
                   OR (
                       first_name = ? COLLATE NOCASE
                       AND last_name = ? COLLATE NOCASE
                   )
            )
            "#,
        )
        .bind(email)
        .bind(first_name)
        .bind(last_name)
        .fetch_one(&mut *tx)
        .await?;

        if exists {
            tx.rollback().await?;
            stats.skipped += 1;
            continue;
        }

        let token = confirm_email::generate_token_with_expiration(
            email.to_string(),
            token_key.to_string(),
            3600,
        )
        .context("Failed to generate imported user password-reset token")?;

        sqlx::query(
            r#"
            INSERT INTO users (
                first_name,
                last_name,
                email,
                password_hash,
                verification_token,
                verified,
                role,
                approved
            )
            VALUES (?, ?, ?, NULL, ?, 0, ?, 1)
            "#,
        )
        .bind(first_name)
        .bind(last_name)
        .bind(email)
        .bind(&token)
        .bind(Permission::User as i64)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        stats.imported += 1;

        let confirmation_url = format!(
            "{}/confirm?token={}",
            cfg.base_url.trim_end_matches('/'),
            token
        );

        // send an email to tell the user to update their password
        if let Err(e) = send_challenge_email(
            cfg,
            &email,
            &first_name,
            &confirmation_url,
            ChallengeEmailType::PasswordReset,
        )
        .await
        {
            log::error!("OpenSim import: failed to send confirmation email to {email}: {e}");
        }
    }

    opensim_pool.close().await;

    Ok(stats)
}
