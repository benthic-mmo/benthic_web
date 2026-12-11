use crate::Plugins;
use anyhow::{Context, Result, bail};
use log::info;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn plugin_manager(plugins: Plugins, opensim_path: PathBuf, plugins_repo: String) -> Result<()> {
    if plugins.bans.enabled {
        let db_path = opensim_path.join(&plugins.bans.db_path);
        install_bans(&opensim_path, &plugins_repo, &db_path.to_string_lossy())
            .context("Failed to install Benthic bans plugin")?;
    }

    if plugins.reports.enabled {
        let db_path = opensim_path.join(&plugins.reports.db_path);
        install_report(&opensim_path, &plugins_repo, &db_path.to_string_lossy())
            .context("Failed to install Benthic reports plugin")?;
    }
    Ok(())
}

const BANS_CRATE: &str = "crates/benthic_bans";
const REPORT_CRATE: &str = "crates/benthic_reports";

enum PluginConfig {
    RobustService {
        ini_section: &'static str,
        service_key: &'static str,
        service_type: &'static str,
        database_key: &'static str,
    },
    RegionModule {
        ini_file: &'static str,
        ini_section: &'static str,
        database_key: &'static str,
    },
}

struct PluginInstall {
    crate_path: &'static str,
    shim_dir: &'static str,
    assembly: &'static str,
    library: &'static str,
    config: PluginConfig,
    display_name: &'static str,
}

const BANS_PLUGIN: PluginInstall = PluginInstall {
    crate_path: BANS_CRATE,
    shim_dir: "Benthic.Bans",
    assembly: "Benthic.Bans.dll",
    library: "libbenthic_bans.so",
    config: PluginConfig::RobustService {
        ini_section: "GatekeeperService",
        service_key: "BansService",
        service_type: "BenthicBansService",
        database_key: "BansDatabasePath",
    },
    display_name: "Benthic bans",
};

const REPORT_PLUGIN: PluginInstall = PluginInstall {
    crate_path: REPORT_CRATE,
    shim_dir: "Benthic.Reports",
    assembly: "Benthic.Reports.dll",
    library: "libbenthic_reports.so",
    config: PluginConfig::RegionModule {
        ini_file: "OpenSim.ini",
        ini_section: "BenthicReports",
        database_key: "DatabasePath",
    },
    display_name: "Benthic reports",
};

pub fn install_bans(
    opensim_path: &PathBuf,
    plugins_repo: &impl AsRef<str>,
    db_path: &str,
) -> Result<()> {
    install_plugin(opensim_path, plugins_repo, db_path, &BANS_PLUGIN)
}

pub fn install_report(
    opensim_path: &PathBuf,
    plugins_repo: &impl AsRef<str>,
    db_path: &str,
) -> Result<()> {
    install_plugin(opensim_path, plugins_repo, db_path, &REPORT_PLUGIN)
}

fn install_plugin(
    opensim_path: &Path,
    plugins_repo: &impl AsRef<str>,
    db_path: &str,
    plugin: &PluginInstall,
) -> Result<()> {
    if !opensim_path.is_dir() {
        bail!(
            "OpenSim bin directory does not exist: {}",
            opensim_path.display()
        );
    }

    let repo = plugins_repo.as_ref();

    let checkout = if repo.starts_with("https://")
        || repo.starts_with("http://")
        || repo.starts_with("ssh://")
        || repo.starts_with("git@")
    {
        let checkout = opensim_path.join("benthic_plugins");

        if !checkout.join(".git").is_dir() {
            if checkout.exists() {
                bail!(
                    "Plugin directory exists but is not a Git checkout: {}",
                    checkout.display()
                );
            }

            run_git(
                &[
                    "clone",
                    "--depth",
                    "1",
                    "--filter=blob:none",
                    "--sparse",
                    "--branch",
                    "main",
                    repo,
                    checkout.to_str().context("Invalid checkout path")?,
                ],
                None,
            )?;
        }

        checkout
    } else {
        let path = PathBuf::from(repo);

        if !path.is_dir() {
            bail!("Plugin repository path does not exist: {}", path.display());
        }

        path.canonicalize()
            .context("Failed to resolve plugin repository path")?
    };

    if checkout.join(".git").is_dir() {
        run_git(
            &["sparse-checkout", "set", BANS_CRATE, REPORT_CRATE],
            Some(&checkout),
        )?;
    }

    let crate_dir = checkout.join(plugin.crate_path);
    let manifest = crate_dir.join("Cargo.toml");

    if !manifest.is_file() {
        bail!("Plugin crate manifest not found: {}", manifest.display());
    }

    run_cargo(
        &[
            "build",
            "--release",
            "--manifest-path",
            manifest.to_str().context("Invalid manifest path")?,
        ],
        &checkout,
    )?;

    let library = checkout.join("target").join("release").join(plugin.library);

    if !library.is_file() {
        bail!(
            "{} library was not produced: {}",
            plugin.display_name,
            library.display()
        );
    }

    let shim_dir = crate_dir.join(plugin.shim_dir);

    if !shim_dir.is_dir() {
        bail!(
            "{} shim directory does not exist: {}",
            plugin.display_name,
            shim_dir.display()
        );
    }

    let status = Command::new("dotnet")
        .args(["build", "-c", "Release"])
        .arg(format!("-p:OpenSimBin={}", opensim_path.display()))
        .current_dir(&shim_dir)
        .status()
        .context("Failed to execute dotnet build")?;

    if !status.success() {
        bail!("dotnet build failed for {}", plugin.display_name);
    }

    let dll = shim_dir
        .join("bin")
        .join("Release")
        .join("net8.0")
        .join(plugin.assembly);

    if !dll.is_file() {
        bail!(
            "{} assembly was not produced: {}",
            plugin.display_name,
            dll.display()
        );
    }

    fs::copy(&dll, opensim_path.join(plugin.assembly))
        .with_context(|| format!("Failed to copy {}", plugin.assembly))?;

    fs::copy(&library, opensim_path.join(plugin.library))
        .with_context(|| format!("Failed to copy {}", plugin.library))?;

    match &plugin.config {
        PluginConfig::RobustService {
            ini_section,
            service_key,
            service_type,
            database_key,
        } => {
            enable_plugin_in_robust_ini(
                opensim_path,
                db_path,
                ini_section,
                service_key,
                service_type,
                database_key,
                plugin.assembly,
            )
            .with_context(|| format!("Failed to configure {}", plugin.display_name))?;
        }

        PluginConfig::RegionModule {
            ini_file,
            ini_section,
            database_key,
        } => {
            enable_region_module_in_ini(opensim_path, db_path, ini_file, ini_section, database_key)
                .with_context(|| format!("Failed to configure {}", plugin.display_name))?;
        }
    }

    info!("{} plugin successfully enabled", plugin.display_name);

    Ok(())
}

fn enable_plugin_in_robust_ini(
    opensim_path: &Path,
    db_path: &str,
    section: &str,
    service_key: &str,
    service_type: &str,
    database_key: &str,
    assembly: &str,
) -> Result<()> {
    let ini_path = opensim_path.join("Robust.ini");

    if !ini_path.is_file() {
        bail!("Robust.ini not found: {}", ini_path.display());
    }

    let contents = fs::read_to_string(&ini_path)
        .context("Failed to read Robust.ini. Are you running in Hypergrid mode?")?;

    let mut lines: Vec<String> = contents.lines().map(String::from).collect();

    let service = format!("\"{assembly}:{service_type}\"");

    upsert_ini_key(&mut lines, section, service_key, &service);

    upsert_ini_key(&mut lines, section, database_key, &format!("\"{db_path}\""));

    let updated = lines.join("\n") + "\n";

    if updated != contents {
        fs::copy(&ini_path, ini_path.with_extension("ini.bak"))
            .context("Failed to back up Robust.ini")?;

        fs::write(&ini_path, updated).context("Failed to update Robust.ini")?;
    }

    Ok(())
}

fn enable_region_module_in_ini(
    opensim_path: &Path,
    db_path: &str,
    ini_file: &str,
    section: &str,
    database_key: &str,
) -> Result<()> {
    let ini_path = opensim_path.join(ini_file);

    if !ini_path.is_file() {
        bail!("{} not found: {}", ini_file, ini_path.display());
    }

    let contents =
        fs::read_to_string(&ini_path).with_context(|| format!("Failed to read {}", ini_file))?;

    let mut lines: Vec<String> = contents.lines().map(String::from).collect();

    upsert_ini_key(&mut lines, section, database_key, &format!("\"{db_path}\""));

    let updated = lines.join("\n") + "\n";

    if updated != contents {
        fs::copy(&ini_path, ini_path.with_extension("ini.bak"))
            .with_context(|| format!("Failed to back up {}", ini_file))?;

        fs::write(&ini_path, updated).with_context(|| format!("Failed to update {}", ini_file))?;
    }

    Ok(())
}

fn upsert_ini_key(lines: &mut Vec<String>, section: &str, key: &str, value: &str) {
    let section_header = format!("[{section}]");

    let section_start = lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case(&section_header));

    let start = match section_start {
        Some(start) => start,
        None => {
            lines.push(String::new());
            lines.push(section_header);
            lines.len() - 1
        }
    };

    let end = lines[start + 1..]
        .iter()
        .position(|line| line.trim().starts_with('['))
        .map(|offset| start + 1 + offset)
        .unwrap_or(lines.len());

    let mut index = start + 1;
    let mut found = false;

    while index < end {
        let trimmed = lines[index].trim();

        if !trimmed.starts_with(';')
            && !trimmed.starts_with('#')
            && let Some((existing_key, _)) = trimmed.split_once('=')
            && existing_key.trim().eq_ignore_ascii_case(key)
        {
            if !found {
                lines[index] = format!("{key} = {value}");
                found = true;
            } else {
                lines.remove(index);
                continue;
            }
        }

        index += 1;
    }

    if !found {
        lines.insert(end, format!("{key} = {value}"));
    }
}

fn remove_ini_key(lines: &mut Vec<String>, section: &str, key: &str) {
    let section_header = format!("[{section}]");

    let Some(start) = lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case(&section_header))
    else {
        return;
    };

    let end = lines[start + 1..]
        .iter()
        .position(|line| line.trim().starts_with('['))
        .map(|offset| start + 1 + offset)
        .unwrap_or(lines.len());

    let mut index = start + 1;

    while index < end {
        let trimmed = lines[index].trim();

        let matches = !trimmed.starts_with(';')
            && !trimmed.starts_with('#')
            && trimmed
                .split_once('=')
                .is_some_and(|(existing_key, _)| existing_key.trim().eq_ignore_ascii_case(key));

        if matches {
            lines.remove(index);
            continue;
        }

        index += 1;
    }
}

fn run_git(args: &[&str], cwd: Option<&Path>) -> Result<()> {
    let mut command = Command::new("git");
    command.args(args);

    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }

    let status = command.status().context("Failed to execute git")?;

    if !status.success() {
        bail!("Git command failed: git {}", args.join(" "));
    }

    Ok(())
}

fn run_cargo(args: &[&str], cwd: &Path) -> Result<()> {
    let status = Command::new("cargo")
        .args(args)
        .current_dir(cwd)
        .status()
        .context("Failed to execute cargo")?;

    if !status.success() {
        bail!("Cargo build failed");
    }

    Ok(())
}
