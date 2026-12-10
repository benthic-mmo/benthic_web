use crate::{Plugins, sim_management::bans::install_bans};
use anyhow::{Context, Result};
use std::path::PathBuf;

pub fn plugin_manager(plugins: Plugins, opensim_path: PathBuf, plugins_repo: String) -> Result<()> {
    if plugins.bans.enabled {
        let db_path = opensim_path.join(&plugins.bans.db_path);
        install_bans(opensim_path, plugins_repo, &db_path.to_string_lossy())
            .context("Failed to install Benthic bans plugin")?;
    }
    Ok(())
}
