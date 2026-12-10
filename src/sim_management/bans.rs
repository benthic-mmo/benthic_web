use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use log::info;

const BANS_CRATE: &str = "crates/benthic_bans";

const BANS_SERVICE: &str = "Benthic.Bans.dll:BenthicBansService";

pub fn install_bans(
    opensim_path: PathBuf,
    plugins_repo: impl AsRef<str>,
    db_path: &str,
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
        run_git(&["sparse-checkout", "set", BANS_CRATE], Some(&checkout))?;
    }

    let manifest = checkout.join(BANS_CRATE).join("Cargo.toml");

    if !manifest.is_file() {
        bail!("Bans crate manifest not found: {}", manifest.display());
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

    let library = checkout
        .join("target")
        .join("release")
        .join("libbenthic_bans.so");

    if !library.is_file() {
        bail!("Bans library was not produced: {}", library.display());
    }

    // Build the C# shim that Robust loads via Assembly.LoadFrom
    let shim_dir = checkout.join(BANS_CRATE).join("Benthic.Bans");

    let status = Command::new("dotnet")
        .args(["build", "-c", "Release"])
        .arg(format!("-p:OpenSimBin={}", opensim_path.display()))
        .current_dir(&shim_dir)
        .status()
        .context("Failed to execute dotnet build")?;

    if !status.success() {
        bail!("dotnet build failed for Benthic.Bans");
    }

    let dll = shim_dir
        .join("bin")
        .join("Release")
        .join("net8.0")
        .join("Benthic.Bans.dll");

    if !dll.is_file() {
        bail!("Bans assembly was not produced: {}", dll.display());
    }

    // Copy both artifacts into bin/ next to Robust.dll
    fs::copy(&dll, opensim_path.join("Benthic.Bans.dll"))
        .context("Failed to copy Benthic.Bans.dll into OpenSim bin")?;
    fs::copy(&library, opensim_path.join("libbenthic_bans.so"))
        .context("Failed to copy libbenthic_bans.so into OpenSim bin")?;

    enable_bans_in_robust_ini(&opensim_path, db_path)
        .context("Failed to enable Benthic bans in Robust.ini")?;

    info!("Bans plugin successfully enabled");
    Ok(())
}

pub fn enable_bans_in_robust_ini(opensim_path: &Path, db_path: &str) -> Result<()> {
    let ini_path = opensim_path.join("Robust.ini");

    if !ini_path.is_file() {
        bail!("Robust.ini not found: {}", ini_path.display());
    }

    let contents = fs::read_to_string(&ini_path)
        .context("Failed to read Robust.ini. Are you running in Hypergrid mode?")?;

    let mut lines: Vec<String> = contents.lines().map(String::from).collect();

    upsert_ini_key(
        &mut lines,
        "GatekeeperService",
        "BansService",
        &format!("\"{BANS_SERVICE}\""),
    );
    upsert_ini_key(
        &mut lines,
        "GatekeeperService",
        "BansDatabasePath",
        &format!("\"{db_path}\""),
    );

    let updated = lines.join("\n") + "\n";

    if updated != contents {
        fs::copy(&ini_path, ini_path.with_extension("ini.bak"))
            .context("Failed to back up Robust.ini")?;

        fs::write(&ini_path, updated).context("Failed to update Robust.ini")?;
    }

    Ok(())
}

/// Insert or replace `key` inside `[section]`, creating the section if missing.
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
        // Insert at the end of the section (before the next header / EOF).
        lines.insert(end, format!("{key} = {value}"));
    }
}

/// Remove every occurrence of `key` inside `[section]`, leaving the rest intact.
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
            // `end` and `index` both shift down by one; re-check the same index.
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
