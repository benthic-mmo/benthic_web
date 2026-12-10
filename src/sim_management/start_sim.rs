use anyhow::{Context, Result, bail};
use rand::{RngExt, distr::Alphanumeric};
use std::thread;
use std::time::{Duration, Instant};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use crate::SimDatabase;

pub fn initialize_ini(opensim_path: &Path, grid_url: &String) -> Result<()> {
    if !opensim_path.is_dir() {
        bail!(
            "OpenSim directory does not exist: {}",
            opensim_path.display()
        );
    }

    let robust_ini = opensim_path.join("Robust.ini");
    let robust_example = opensim_path.join("Robust.HG.ini.example");

    let opensim_ini = opensim_path.join("OpenSim.ini");
    let opensim_example = opensim_path.join("OpenSim.ini.example");

    ensure_ini(&robust_ini, &robust_example)?;
    ensure_ini(&opensim_ini, &opensim_example)?;

    let password: String = rand::rng()
        .sample_iter(&Alphanumeric)
        .take(32)
        .map(char::from)
        .collect();

    for (ini, port) in [(&robust_ini, "8004"), (&opensim_ini, "8005")] {
        update_ini_setting(ini, "Network", "ConsoleUser", "\"benthic\"")?;
        update_ini_setting(ini, "Network", "ConsolePass", &format!("\"{password}\""))?;
        update_ini_setting(ini, "Network", "ConsolePort", port)?;
        update_ini_setting(ini, "Startup", "console", "rest")?;
    }

    let gatekeeper = format!("\"{}\"", grid_url.replace(":8003", ":8002"));
    update_ini_setting(&robust_ini, "Hypergrid", "GatekeeperURI", &gatekeeper)?;
    update_ini_setting(&robust_ini, "Hypergrid", "HomeURI", &gatekeeper)?;

    set_robust_log_level(opensim_path, "DEBUG")?;

    Ok(())
}

fn set_robust_log_level(opensim_path: &Path, level: &str) -> Result<()> {
    // Robust runs as `dotnet Robust.dll`, so the config file is `Robust.dll.config`.
    // Some distributions ship `Robust.exe.config` instead; accept either.
    let candidates = ["Robust.dll.config", "Robust.exe.config"];

    let config_path = candidates
        .iter()
        .map(|name| opensim_path.join(name))
        .find(|path| path.is_file())
        .with_context(|| {
            format!(
                "Neither Robust.dll.config nor Robust.exe.config found in {}",
                opensim_path.display()
            )
        })?;

    let contents = fs::read_to_string(&config_path)
        .with_context(|| format!("Failed to read {}", config_path.display()))?;

    let updated = replace_root_level(&contents, level);

    if updated != contents {
        backup_ini(&config_path)?;

        fs::write(&config_path, updated)
            .with_context(|| format!("Failed to update {}", config_path.display()))?;
    }

    Ok(())
}

fn replace_root_level(contents: &str, level: &str) -> String {
    let mut result = String::with_capacity(contents.len());

    let mut in_root = false;
    let mut depth: i32 = 0;

    for line in contents.lines() {
        let trimmed = line.trim();

        let opens_root = trimmed.starts_with("<root>")
            || (trimmed.starts_with("<root ") && !trimmed.starts_with("<root/>"));
        let closes_root = trimmed.starts_with("</root>");

        if opens_root {
            in_root = true;
            depth = 1;
        } else if in_root && trimmed.starts_with('<') && !trimmed.starts_with("</") {
            depth += 1;
        } else if in_root && trimmed.starts_with("</") {
            depth -= 1;
        }

        let is_level = in_root
            && depth == 1
            && (trimmed.starts_with("<level ") || trimmed.starts_with("<level/>"));

        if is_level {
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            result.push_str(&format!("{indent}<level value=\"{level}\" />\n"));
        } else {
            result.push_str(line);
            result.push('\n');
        }

        if closes_root {
            in_root = false;
            depth = 0;
        }
    }

    if !contents.ends_with('\n') && result.ends_with('\n') {
        result.pop();
    }

    result
}

fn ensure_ini(destination: &Path, example: &Path) -> Result<()> {
    if destination.is_file() {
        return Ok(());
    }

    if !example.is_file() {
        bail!("INI example file not found: {}", example.display());
    }

    fs::copy(example, destination).with_context(|| {
        format!(
            "Failed to copy {} to {}",
            example.display(),
            destination.display()
        )
    })?;

    Ok(())
}

fn update_ini_setting(ini_path: &Path, section: &str, key: &str, value: &str) -> Result<()> {
    let contents = fs::read_to_string(ini_path)
        .with_context(|| format!("Failed to read {}", ini_path.display()))?;

    let mut lines: Vec<String> = contents.lines().map(String::from).collect();

    let section_start = lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case(&format!("[{section}]")));

    let start = match section_start {
        Some(start) => start,
        None => {
            lines.push(String::new());
            lines.push(format!("[{section}]"));
            lines.len() - 1
        }
    };

    let end = lines[start + 1..]
        .iter()
        .position(|line| line.trim().starts_with('['))
        .map(|offset| start + 1 + offset)
        .unwrap_or(lines.len());

    let mut found = false;
    let mut index = start + 1;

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
        lines.insert(index, format!("{key} = {value}"));
    }

    let updated = lines.join("\n") + "\n";

    if updated != contents {
        backup_ini(ini_path)?;

        fs::write(ini_path, updated)
            .with_context(|| format!("Failed to update {}", ini_path.display()))?;
    }

    Ok(())
}

fn backup_ini(ini_path: &Path) -> Result<()> {
    let backup_path = PathBuf::from(format!("{}.bak", ini_path.display()));

    if !backup_path.exists() {
        fs::copy(ini_path, &backup_path)
            .with_context(|| format!("Failed to back up {}", ini_path.display()))?;
    }

    Ok(())
}

fn configure_database_ini(opensim_path: &Path, source: DatabaseSource) -> Result<()> {
    let connection_string = match source {
        DatabaseSource::Managed(db) => format!(
            "\"Data Source=127.0.0.1;Port=3307;Database=opensim;User ID={};Password={};Old Guids=true;SslMode=None;\"",
            db.username, db.password,
        ),
        DatabaseSource::External(db) => format!(
            "\"Data Source={};Port={};Database=opensim;User ID={};Password={};Old Guids=true;SslMode=None;\"",
            db.url, db.port, db.username, db.password,
        ),
    };

    for filename in ["Robust.ini", "OpenSim.ini"] {
        let ini = opensim_path.join(filename);

        update_ini_setting(
            &ini,
            "DatabaseService",
            "StorageProvider",
            "\"OpenSim.Data.MySQL.dll\"",
        )?;

        update_ini_setting(
            &ini,
            "DatabaseService",
            "ConnectionString",
            &connection_string,
        )?;
    }

    Ok(())
}

pub fn initialize_opensim(
    opensim_path: &Path,
    database_path: &Path,
    external_db: Option<&SimDatabase>,
) -> Result<OpenSimProcesses> {
    if !opensim_path.is_dir() {
        bail!(
            "OpenSim directory does not exist: {}",
            opensim_path.display()
        );
    }

    let managed_database = match external_db {
        Some(_) => None,
        None => {
            let db = initialize_database(database_path)?;
            log::info!("MariaDB socket: {}", db.socket.display());
            log::info!("MariaDB PID: {}", db.child.id());
            Some(db)
        }
    };

    match (&managed_database, external_db) {
        (Some(db), None) => configure_database_ini(opensim_path, DatabaseSource::Managed(db))?,
        (None, Some(db)) => configure_database_ini(opensim_path, DatabaseSource::External(db))?,
        _ => unreachable!("managed_database and external_db are mutually exclusive"),
    }

    let log_dir = opensim_path.join("logs");
    fs::create_dir_all(&log_dir)?;

    let robust_log = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(log_dir.join("robust.log"))
        .context("Failed to open ROBUST log")?;

    let robust_stderr = robust_log.try_clone()?;

    let opensim_log = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(log_dir.join("opensim.log"))
        .context("Failed to open OpenSim log")?;

    let opensim_stderr = opensim_log.try_clone()?;

    let robust = Command::new("dotnet")
        .arg("Robust.dll")
        .current_dir(opensim_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(robust_log))
        .stderr(Stdio::from(robust_stderr))
        .spawn()
        .context("Failed to start ROBUST")?;

    let opensim = match Command::new("./opensim.sh")
        .current_dir(opensim_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(opensim_log))
        .stderr(Stdio::from(opensim_stderr))
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            let mut robust = robust;
            let _ = robust.kill();
            let _ = robust.wait();

            return Err(e).context("Failed to start OpenSim simulator");
        }
    };

    Ok(OpenSimProcesses {
        database: managed_database,
        robust,
        opensim,
    })
}

impl Drop for ManagedDatabase {
    fn drop(&mut self) {
        let _ = Command::new("mariadb-admin")
            .arg(format!("--socket={}", self.socket.display()))
            .arg("--user=root")
            .arg("shutdown")
            .status();

        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }

        let _ = self.child.wait();
    }
}

pub struct ManagedDatabase {
    child: Child,
    socket: PathBuf,
    username: String,
    password: String,
}

enum DatabaseSource<'a> {
    Managed(&'a ManagedDatabase),
    External(&'a SimDatabase),
}

pub struct OpenSimProcesses {
    pub database: Option<ManagedDatabase>,
    pub robust: Child,
    pub opensim: Child,
}

pub fn initialize_database(database_path: &Path) -> Result<ManagedDatabase> {
    let data_dir = database_path.join("data");
    let run_dir = database_path.join("run");
    let log_dir = database_path.join("logs");

    fs::create_dir_all(&data_dir)?;
    fs::create_dir_all(&run_dir)?;
    fs::create_dir_all(&log_dir)?;

    let socket = run_dir.join("mariadb.sock");
    let pid_file = run_dir.join("mariadb.pid");
    let error_log = log_dir.join("mariadb.log");

    if !data_dir.join("mysql").is_dir() {
        let output = Command::new("/usr/bin/mariadb-install-db")
            .arg("--no-defaults")
            .arg(format!("--datadir={}", data_dir.display()))
            .arg("--auth-root-authentication-method=normal")
            .arg("--skip-test-db")
            .output()
            .context(
                "Could not execute /usr/bin/mariadb-install-db. Is mariadb-server installed?",
            )?;

        if !output.status.success() {
            bail!(
                "MariaDB initialization failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    let username = "opensim".to_string();

    let password: String = rand::rng()
        .sample_iter(&Alphanumeric)
        .take(32)
        .map(char::from)
        .collect();

    let child = Command::new("mariadbd")
        .arg(format!("--datadir={}", data_dir.display()))
        .arg(format!("--socket={}", socket.display()))
        .arg(format!("--pid-file={}", pid_file.display()))
        .arg(format!("--log-error={}", error_log.display()))
        .arg("--bind-address=127.0.0.1")
        .arg("--port=3307")
        .arg("--skip-name-resolve")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .context("Failed to start MariaDB")?;

    let mut database = ManagedDatabase {
        child,
        socket,
        username,
        password,
    };

    wait_for_database(&mut database)?;

    configure_database(&database)?;

    Ok(database)
}

fn wait_for_database(database: &mut ManagedDatabase) -> Result<()> {
    let start = Instant::now();

    loop {
        if database.child.try_wait()?.is_some() {
            bail!("MariaDB exited during startup");
        }

        let result = Command::new("mariadb-admin")
            .arg(format!("--socket={}", database.socket.display()))
            .arg("--user=root")
            .arg("ping")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        if result.is_ok_and(|status| status.success()) {
            return Ok(());
        }

        if start.elapsed() > Duration::from_secs(30) {
            bail!("MariaDB did not become ready within 30 seconds");
        }

        thread::sleep(Duration::from_millis(500));
    }
}

fn configure_database(database: &ManagedDatabase) -> Result<()> {
    let sql = format!(
        "
        CREATE DATABASE IF NOT EXISTS opensim;

        CREATE USER IF NOT EXISTS '{}'@'127.0.0.1'
        IDENTIFIED BY '{}';

        ALTER USER '{}'@'127.0.0.1'
        IDENTIFIED BY '{}';

        GRANT ALL PRIVILEGES ON opensim.*
        TO '{}'@'127.0.0.1';

        FLUSH PRIVILEGES;
        ",
        database.username,
        database.password,
        database.username,
        database.password,
        database.username,
    );

    let status = Command::new("mariadb")
        .arg(format!("--socket={}", database.socket.display()))
        .arg("--user=root")
        .arg("-e")
        .arg(sql)
        .status()
        .context("Failed to configure MariaDB database and user")?;

    if !status.success() {
        bail!("Failed to create OpenSim database or database user");
    }

    Ok(())
}
