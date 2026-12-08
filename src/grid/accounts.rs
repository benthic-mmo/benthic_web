use log::{error, info, warn};
use reqwest::Client;
use sqlx::SqlitePool;
use std::error::Error;
use uuid::Uuid;

use crate::{
    SiteConfig,
    db::{get_grid_principal_id, set_grid_link},
};

pub async fn opensim_create_account(
    client: &Client,
    pool: &SqlitePool,
    config: &SiteConfig,
    first_name: &str,
    last_name: &str,
    password: &str,
    email: &str,
    user_id: i64,
) -> Result<(), Box<dyn Error>> {
    let robust_url = format!("{}/accounts", config.grid_url);
    let principal_id = Uuid::new_v4().to_string();

    let params = [
        ("METHOD", "createuser"),
        ("FirstName", first_name),
        ("LastName", last_name),
        ("Password", password),
        ("PrincipalID", principal_id.as_str()),
        ("Email", email),
    ];

    let res = client.post(robust_url).form(&params).send().await?;

    let status = res.status();
    let body = res.text().await?;

    if body.contains("<result>Failure</result>") {
        error!(
            "ROBUST createuser rejected request: HTTP {}\nResponse: {}",
            status, body
        );

        return Err(format!(
            "ROBUST rejected account creation: HTTP {}: {}",
            status, body
        )
        .into());
    }

    if !(status.is_success() && body.contains("<PrincipalID>")) {
        return Err(format!("Unexpected response: {}", body).into());
    }

    match set_grid_link(pool, user_id, &principal_id, first_name, last_name).await {
        Ok(true) => {
            info!(
                "Grid account created and linked: {} {}",
                first_name, last_name
            );
        }
        Ok(false) => {
            warn!(
                "Grid account created for user {} but set_grid_link updated 0 rows \
                 (already linked or user row missing)",
                user_id
            );
        }
        Err(e) => {
            error!(
                "Grid account created for user {} ({}) but DB link failed: {}",
                user_id, principal_id, e
            );
        }
    }

    Ok(())
}

pub async fn opensim_set_password(
    client: &Client,
    config: &SiteConfig,
    principal_id: &str,
    new_password: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let robust_auth_url = format!("{}/auth/plain", config.grid_url.trim_end_matches('/'));

    let params = [
        ("METHOD", "setpassword"),
        ("PRINCIPAL", principal_id),
        ("PASSWORD", new_password),
    ];

    let res = client.post(&robust_auth_url).form(&params).send().await?;

    let status = res.status();
    let body = res.text().await?;

    if status.is_success() && body.contains("<Result>Success</Result>") {
        info!("ROBUST password updated for principal {}", principal_id);
        Ok(())
    } else {
        error!(
            "ROBUST password update failed for {}: HTTP {}",
            principal_id, status
        );

        Err(format!("ROBUST password update failed: HTTP {}: {}", status, body).into())
    }
}

async fn opensim_update_account_field(
    client: &Client,
    pool: &SqlitePool,
    config: &SiteConfig,
    user_id: i64,
    fields: &[(&str, &str)],
    operation: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let Some(principal_id) = get_grid_principal_id(pool, user_id).await? else {
        info!(
            "No OpenSimulator account linked to website user {}",
            user_id
        );
        return Ok(());
    };

    let robust_url = format!("{}/accounts", config.grid_url.trim_end_matches('/'));

    let mut params = vec![
        ("METHOD", "setaccount"),
        ("PrincipalID", principal_id.as_str()),
    ];

    params.extend_from_slice(fields);

    let res = client.post(&robust_url).form(&params).send().await?;

    let status = res.status();
    let body = res.text().await?;

    if !status.is_success() || body.contains("<result>Failure</result>") {
        error!(
            "ROBUST {} failed for user {} ({}): HTTP {}: {}",
            operation, user_id, principal_id, status, body
        );

        return Err(format!("ROBUST {} failed: HTTP {}: {}", operation, status, body).into());
    }

    info!(
        "OpenSimulator {} updated for website user {} ({})",
        operation, user_id, principal_id
    );

    Ok(())
}

pub async fn opensim_update_name(
    client: &Client,
    pool: &SqlitePool,
    config: &SiteConfig,
    user_id: i64,
    first_name: &str,
    last_name: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    opensim_update_account_field(
        client,
        pool,
        config,
        user_id,
        &[("FirstName", first_name), ("LastName", last_name)],
        "name",
    )
    .await
}

pub async fn opensim_update_email(
    client: &Client,
    pool: &SqlitePool,
    config: &SiteConfig,
    user_id: i64,
    email: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    opensim_update_account_field(client, pool, config, user_id, &[("Email", email)], "email").await
}

pub async fn opensim_set_userlevel(
    client: &Client,
    pool: &SqlitePool,
    config: &SiteConfig,
    user_id: i64,
    user_level: i32,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let user_level = user_level.to_string();

    opensim_update_account_field(
        client,
        pool,
        config,
        user_id,
        &[("UserLevel", &user_level)],
        "user level",
    )
    .await
}
pub async fn opensim_disable_account(
    client: &Client,
    pool: &SqlitePool,
    config: &SiteConfig,
    user_id: i64,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    opensim_set_userlevel(client, pool, config, user_id, -1).await
}

pub async fn opensim_enable_account(
    client: &Client,
    pool: &SqlitePool,
    config: &SiteConfig,
    user_id: i64,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    opensim_set_userlevel(client, pool, config, user_id, 0).await
}

pub async fn opensim_delete_account(
    client: &Client,
    pool: &SqlitePool,
    config: &SiteConfig,
    user_id: i64,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    // TODO: Implement permanent OpenSimulator account and avatar deletion.
    // For now, disable login instead of deleting the account.

    opensim_disable_account(client, pool, config, user_id).await?;

    info!(
        "OpenSimulator account deletion deferred; login disabled for website user {}",
        user_id
    );

    Ok(())
}
