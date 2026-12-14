use crate::Plugins;
use anyhow::{Context, Result, bail};
use log::info;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const BANS_CRATE: &str = "crates/benthic_bans";
const REPORT_CRATE: &str = "crates/benthic_reports";
const ROBUST_INI: &str = "Robust.ini";

pub fn plugin_manager(plugins: Plugins, opensim_path: PathBuf) -> Result<()> {
    if plugins.bans.enabled {
        install_bans(
            &opensim_path,
            &plugins.plugins_repo,
            &plugins.bans.db_path.to_string_lossy(),
        )
        .context("Failed to install Benthic bans plugin")?;
    }

    if plugins.reports.enabled {
        install_report(
            &opensim_path,
            &plugins.plugins_repo,
            &plugins.reports.db_path.to_string_lossy(),
        )
        .context("Failed to install Benthic reports plugin")?;
    }

    Ok(())
}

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
    display_name: &'static str,
    config: PluginConfig,
}

const BANS_PLUGIN: PluginInstall = PluginInstall {
    crate_path: BANS_CRATE,
    shim_dir: "Benthic.Bans",
    assembly: "Benthic.Bans.dll",
    library: "libbenthic_bans.so",
    display_name: "Benthic bans",
    config: PluginConfig::RobustService {
        ini_section: "GatekeeperService",
        service_key: "BansService",
        service_type: "BenthicBansService",
        database_key: "BansDatabasePath",
    },
};

const REPORT_PLUGIN: PluginInstall = PluginInstall {
    crate_path: REPORT_CRATE,
    shim_dir: "Benthic.Reports",
    assembly: "Benthic.Reports.dll",
    library: "libbenthic_reports.so",
    display_name: "Benthic reports",
    config: PluginConfig::RegionModule {
        ini_file: "OpenSim.ini",
        ini_section: "BenthicReports",
        database_key: "DatabasePath",
    },
};

pub fn install_bans(
    opensim_path: &Path,
    plugins_repo: &impl AsRef<str>,
    db_path: &str,
) -> Result<()> {
    install_plugin(opensim_path, plugins_repo.as_ref(), db_path, &BANS_PLUGIN)
}

pub fn install_report(
    opensim_path: &Path,
    plugins_repo: &impl AsRef<str>,
    db_path: &str,
) -> Result<()> {
    install_plugin(opensim_path, plugins_repo.as_ref(), db_path, &REPORT_PLUGIN)
}

fn install_plugin(
    opensim_path: &Path,
    plugins_repo: &str,
    db_path: &str,
    plugin: &PluginInstall,
) -> Result<()> {
    if !opensim_path.is_dir() {
        bail!(
            "OpenSim bin directory does not exist: {}",
            opensim_path.display()
        );
    }

    let checkout = resolve_checkout(opensim_path, plugins_repo)?;

    if is_remote_repository(plugins_repo) {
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

    build_rust_plugin(&checkout, &manifest, plugin)?;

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

    build_dotnet_shim(&shim_dir, opensim_path, plugin)?;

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

    copy_plugin_files(&dll, &library, opensim_path, plugin)?;

    configure_plugin(opensim_path, db_path, plugin)?;

    info!("{} plugin successfully enabled", plugin.display_name);

    Ok(())
}

fn resolve_checkout(opensim_path: &Path, repo: &str) -> Result<PathBuf> {
    if is_remote_repository(repo) {
        let checkout = opensim_path.join("benthic_plugins");

        if checkout.join(".git").is_dir() {
            // If it's already cloned, fetch the latest changes before returning
            info!("Fetching latest changes for plugins from {}", repo);

            run_git(&["fetch", "--all", "--tags"], Some(&checkout))
                .context("Failed to fetch latest plugins from remote")?;

            run_git(&["reset", "--hard", "origin/main"], Some(&checkout))
                .context("Failed to reset checkout to origin/main")?;

            return Ok(checkout);
        }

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

        Ok(checkout)
    } else {
        let path = Path::new(repo);

        if !path.is_dir() {
            bail!("Plugin repository path does not exist: {}", path.display());
        }

        path.canonicalize()
            .context("Failed to resolve plugin repository path")
    }
}

fn is_remote_repository(repo: &str) -> bool {
    repo.starts_with("https://")
        || repo.starts_with("http://")
        || repo.starts_with("ssh://")
        || repo.starts_with("git@")
}

fn build_rust_plugin(checkout: &Path, manifest: &Path, plugin: &PluginInstall) -> Result<()> {
    run_cargo(
        &[
            "build",
            "--release",
            "--manifest-path",
            manifest.to_str().context("Invalid manifest path")?,
        ],
        checkout,
    )
    .with_context(|| format!("Failed to build {}", plugin.display_name))
}

fn build_dotnet_shim(shim_dir: &Path, opensim_path: &Path, plugin: &PluginInstall) -> Result<()> {
    let status = Command::new("dotnet")
        .args(["build", "-c", "Release"])
        .arg(format!("-p:OpenSimBin={}", opensim_path.display()))
        .current_dir(shim_dir)
        .status()
        .context("Failed to execute dotnet build")?;

    if !status.success() {
        bail!("dotnet build failed for {}", plugin.display_name);
    }

    Ok(())
}

fn copy_plugin_files(
    dll: &Path,
    library: &Path,
    opensim_path: &Path,
    plugin: &PluginInstall,
) -> Result<()> {
    fs::copy(dll, opensim_path.join(plugin.assembly))
        .with_context(|| format!("Failed to copy {}", plugin.assembly))?;

    fs::copy(library, opensim_path.join(plugin.library))
        .with_context(|| format!("Failed to copy {}", plugin.library))?;

    Ok(())
}

fn configure_plugin(opensim_path: &Path, db_path: &str, plugin: &PluginInstall) -> Result<()> {
    match &plugin.config {
        PluginConfig::RobustService {
            ini_section,
            service_key,
            service_type,
            database_key,
        } => {
            let service = format!("\"{}:{}\"", plugin.assembly, service_type);

            update_ini_file(&opensim_path.join(ROBUST_INI), |lines| {
                upsert_ini_key(lines, ini_section, service_key, &service);
                upsert_ini_key(lines, ini_section, database_key, &format!("\"{db_path}\""));
            })
            .context("Failed to configure Robust.ini")?;
        }

        PluginConfig::RegionModule {
            ini_file,
            ini_section,
            database_key,
        } => {
            update_ini_file(&opensim_path.join(ini_file), |lines| {
                upsert_ini_key(lines, ini_section, database_key, &format!("\"{db_path}\""));
            })
            .with_context(|| format!("Failed to configure {ini_file}"))?;
        }
    }

    Ok(())
}

fn update_ini_file(path: &Path, update: impl FnOnce(&mut Vec<String>)) -> Result<()> {
    if !path.is_file() {
        bail!("INI file not found: {}", path.display());
    }

    let contents =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;

    let mut lines: Vec<String> = contents.lines().map(String::from).collect();

    update(&mut lines);

    let updated = lines.join("\n") + "\n";

    if updated != contents {
        fs::copy(path, path.with_extension("ini.bak"))
            .with_context(|| format!("Failed to back up {}", path.display()))?;

        fs::write(path, updated).with_context(|| format!("Failed to update {}", path.display()))?;
    }

    Ok(())
}

fn upsert_ini_key(lines: &mut Vec<String>, section: &str, key: &str, value: &str) {
    let section_header = format!("[{section}]");

    let start = match lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case(&section_header))
    {
        Some(start) => start,
        None => {
            if !lines.is_empty() && !lines.last().is_some_and(|line| line.trim().is_empty()) {
                lines.push(String::new());
            }

            lines.push(section_header);
            lines.len() - 1
        }
    };

    let mut end = find_section_end(lines, start);
    let mut index = start + 1;
    let mut found = false;

    while index < end {
        let trimmed = lines[index].trim();

        let matches = !trimmed.starts_with(';')
            && !trimmed.starts_with('#')
            && trimmed
                .split_once('=')
                .is_some_and(|(existing_key, _)| existing_key.trim().eq_ignore_ascii_case(key));

        if matches {
            if found {
                lines.remove(index);
                end -= 1;
                continue;
            }

            lines[index] = format!("{key} = {value}");
            found = true;
        }

        index += 1;
    }

    if !found {
        lines.insert(end, format!("{key} = {value}"));
    }
}

fn find_section_end(lines: &[String], start: usize) -> usize {
    lines[start + 1..]
        .iter()
        .position(|line| line.trim().starts_with('['))
        .map(|offset| start + 1 + offset)
        .unwrap_or(lines.len())
}

fn run_git(args: &[&str], cwd: Option<&Path>) -> Result<()> {
    run_command("git", args, cwd)
}

fn run_cargo(args: &[&str], cwd: &Path) -> Result<()> {
    run_command("cargo", args, Some(cwd))
}

fn run_command(program: &str, args: &[&str], cwd: Option<&Path>) -> Result<()> {
    let mut command = Command::new(program);
    command.args(args);

    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }

    let status = command
        .status()
        .with_context(|| format!("Failed to execute {program}"))?;

    if !status.success() {
        bail!("{program} command failed: {}", args.join(" "));
    }

    Ok(())
}
