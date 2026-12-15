use anyhow::{Context, Result, bail};
use rand::{RngExt, distr::Alphanumeric};
use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{ConsoleConfig, GridConfig, OpensimPaths, SimDatabase};

/// currently unused.
/// these can be used to kill the managed processes.
pub struct OpenSimProcesses {
    pub _database: Option<ManagedDatabase>,
    pub _robust: Child,
    pub _opensim: Child,
}

const ROBUST_INI: &str = "Robust.ini";
const OPENSIM_INI: &str = "OpenSim.ini";
const GRID_COMMON_INI: &str = "config-include/GridCommon.ini";
const REGIONS_INI: &str = "Regions/Regions.ini";
const ROBUST_SERVICES: &[&str] = &[
    "AssetService",
    "InventoryService",
    "GridService",
    "EstateService",
    "AvatarService",
    "AgentPreferencesService",
    "PresenceService",
    "UserAccountService",
    "GridUserService",
    "AuthenticationService",
    "FriendsService",
    "MapImageService",
    "MuteListService",
    "UserAgentService",
];
/// This generates a local db.
/// ignores the config you have in your cfg unless set.
const DATABASE_NAME: &str = "opensim";
const DATABASE_HOST: &str = "127.0.0.1";
const DATABASE_PORT: u16 = 3307;
const DATABASE_USER: &str = "opensim";

const DATABASE_START_TIMEOUT: Duration = Duration::from_secs(30);
const DATABASE_POLL_INTERVAL: Duration = Duration::from_millis(500);

pub fn initialize_ini(
    opensim_path: &Path,
    grid: &GridConfig,
    console: &Option<ConsoleConfig>,
    base_url: &str,
    external_db: &Option<SimDatabase>,
    grid_name: &str,
) -> Result<Option<String>> {
    if !opensim_path.is_dir() {
        bail!(
            "OpenSim directory does not exist: {}",
            opensim_path.display()
        );
    }

    ensure_ini(
        &opensim_path.join(ROBUST_INI),
        &opensim_path.join("Robust.HG.ini.example"),
    )?;
    ensure_ini(
        &opensim_path.join(REGIONS_INI),
        &opensim_path.join("Regions/Regions.ini.example"),
    )?;
    ensure_ini(
        &opensim_path.join(OPENSIM_INI),
        &opensim_path.join("OpenSim.ini.example"),
    )?;
    ensure_ini(
        &opensim_path.join(GRID_COMMON_INI),
        &opensim_path.join("config-include/GridCommon.ini.example"),
    )?;
    let public_host = extract_host(base_url)?;

    let gatekeeper = format!("\"http://{public_host}:{}/\"", grid.grid_port);

    let internal_url = format!(
        "{}:{}",
        grid.grid_url.trim_end_matches('/'),
        grid.internal_port
    );

    let regions_ini = opensim_path.join(REGIONS_INI);

    let console = match console {
        Some(c) => c,
        None => &ConsoleConfig {
            user: "opensim".to_string(),
            pass: generate_password(),
            url: grid.grid_url.clone(),
            robust_port: 8004,
            opensim_port: 8005,
        },
    };

    for (filename, port_key, port) in [
        (ROBUST_INI, "ConsolePort", console.robust_port),
        (OPENSIM_INI, "console_port", console.opensim_port),
    ] {
        let ini = opensim_path.join(filename);

        update_ini_setting(&ini, "Network", "ConsoleUser", &console.user)?;
        update_ini_setting(&ini, "Network", "ConsolePass", &console.pass)?;
        update_ini_setting(&ini, "Network", port_key, &port.to_string())?;
        update_ini_setting(&ini, "Startup", "console", "rest")?;
    }

    let robust_ini = opensim_path.join(ROBUST_INI);

    let region_name = update_all_region_sections(&regions_ini, &public_host, grid.udp_port)?;
    let region_key = region_name.replace(' ', "_");
    update_ini_setting(
        &robust_ini,
        "GridService",
        &format!("Region_{region_key}"),
        "\"DefaultRegion,FallbackRegion\"",
    )?;

    update_ini_setting(&robust_ini, "Hypergrid", "GatekeeperURI", &gatekeeper)?;
    update_ini_setting(&robust_ini, "Hypergrid", "HomeURI", &gatekeeper)?;

    update_ini_setting(
        &robust_ini,
        "Const",
        "PublicPort",
        &format!("\"{}\"", grid.grid_port),
    )?;
    update_ini_setting(
        &robust_ini,
        "Const",
        "PrivatePort",
        &format!("\"{}\"", grid.internal_port),
    )?;
    update_ini_setting(
        &robust_ini,
        "Const",
        "BaseHostname",
        &format!("\"{public_host}\""),
    )?;
    update_ini_setting(
        &robust_ini,
        "Const",
        "BaseURL",
        &format!("\"http://{public_host}\""),
    )?;

    update_ini_setting(
        &robust_ini,
        "AuthenticationService",
        "AllowSetPassword",
        "true",
    )?;
    update_ini_setting(&robust_ini, "UserAccountService", "AllowCreateUser", "true")?;
    update_ini_setting(&robust_ini, "UserAccountService", "AllowSetAccount", "true")?;

    let opensim_ini = opensim_path.join(OPENSIM_INI);

    update_ini_setting(&opensim_ini, "WebStats", "enabled", "true")?;
    update_ini_setting(
        &opensim_ini,
        "Architecture",
        "Include-Architecture",
        "\"config-include/GridHypergrid.ini\"",
    )?;
    update_ini_setting(
        &opensim_ini,
        "Network",
        "http_listener_port",
        &grid.http_port.to_string(),
    )?;
    update_ini_setting(
        &opensim_ini,
        "Network",
        "ExternalHostName",
        &format!("\"{public_host}\""),
    )?;

    configure_grid_common_ini(
        opensim_path,
        &internal_url,
        &public_host,
        grid.grid_port,
        grid.internal_port,
    )?;

    configure_grid_info(&robust_ini, base_url, &gatekeeper, grid_name, grid)?;

    let managed_password = configure_database_ini(opensim_path, external_db)?;

    set_robust_log_level(opensim_path, "DEBUG")?;

    Ok(managed_password)
}

fn update_all_region_sections(path: &Path, public_host: &str, udp_port: i64) -> Result<String> {
    let mut first_region: Option<String> = None;

    update_ini(path, |lines| {
        let mut sections: Vec<String> = lines
            .iter()
            .filter_map(|l| {
                let t = l.trim();
                if t.starts_with('[')
                    && t.ends_with(']')
                    && !t.starts_with(';')
                    && !t.starts_with('#')
                {
                    Some(t[1..t.len() - 1].to_string())
                } else {
                    None
                }
            })
            .collect();

        if sections.is_empty() {
            sections.push("Default Region".to_string());
        }

        for section in &sections {
            upsert_ini_key(
                lines,
                section,
                "ExternalHostName",
                &format!("\"{public_host}\""),
            );
            upsert_ini_key(lines, section, "InternalPort", &udp_port.to_string());
        }

        first_region = sections.into_iter().next();
    })?;

    first_region.context("No region sections found in Regions.ini")
}

fn configure_grid_common_ini(
    opensim_path: &Path,
    grid_url: &str,
    public_host: &str,
    public_port: i64,
    private_port: i64,
) -> Result<()> {
    let ini = opensim_path.join(GRID_COMMON_INI);
    let internal_url = format!("\"{}\"", grid_url.trim_end_matches('/'));

    update_ini_setting(
        &ini,
        "Const",
        "BaseURL",
        &format!("\"http://{public_host}\""),
    )?;
    update_ini_setting(&ini, "Const", "PublicPort", &format!("\"{public_port}\""))?;
    update_ini_setting(&ini, "Const", "PrivatePort", &format!("\"{private_port}\""))?;

    let gatekeeper = format!("\"http://{public_host}:{public_port}/\"");
    update_ini_setting(&ini, "Hypergrid", "GatekeeperURI", &gatekeeper)?;
    update_ini_setting(&ini, "Hypergrid", "HomeURI", &gatekeeper)?;

    for (section, key) in [
        ("AssetService", "AssetServerURI"),
        ("InventoryService", "InventoryServerURI"),
        ("GridService", "GridServerURI"),
        ("EstateService", "EstateServerURI"),
        ("AvatarService", "AvatarServerURI"),
        ("AgentPreferencesService", "AgentPreferencesServerURI"),
        ("PresenceService", "PresenceServerURI"),
        ("UserAccountService", "UserAccountServerURI"),
        ("GridUserService", "GridUserServerURI"),
        ("AuthenticationService", "AuthenticationServerURI"),
        ("FriendsService", "FriendsServerURI"),
        ("MapImageService", "MapImageServerURI"),
        ("MuteListService", "MuteListServerURI"),
    ] {
        update_ini_setting(&ini, section, key, &internal_url)?;
    }

    Ok(())
}
fn configure_grid_info(
    robust_ini: &Path,
    base_url: &str,
    gatekeeper: &str,
    grid_name: &str,
    grid: &GridConfig,
) -> Result<()> {
    let base = base_url.trim_end_matches('/');
    let login = format!("\"{base}:{}/\"", grid.grid_port);
    let url = |path: &str| format!("\"{base}/{path}\"");

    for (key, value) in [
        ("login", login.as_str()),
        ("gridname", &format!("\"{grid_name}\"")),
        ("gridnick", &format!("\"{grid_name}\"")),
        ("welcome", &url("")),
        ("register", &url("signup")),
        ("help", &url("help")),
        ("about", &url("about")),
        ("password", &url("account/password")),
        ("economy", &url("economy")),
        ("gatekeeper", gatekeeper),
        ("uas", gatekeeper),
    ] {
        update_ini_setting(robust_ini, "GridInfoService", key, value)?;
    }

    Ok(())
}

fn extract_host(url: &str) -> Result<String> {
    let authority = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");

    let host = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map(|(host, _)| format!("{host}]"))
            .unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    };

    if host.is_empty() {
        bail!("Invalid grid URL: {url}");
    }

    Ok(host)
}

fn configure_database_ini(
    opensim_path: &Path,
    external_db: &Option<SimDatabase>,
) -> Result<Option<String>> {
    let managed_password = if external_db.is_none() {
        Some(generate_password())
    } else {
        None
    };

    let connection_string = match (external_db, managed_password.as_deref()) {
        (Some(db), None) => format!(
            "\"Data Source={};Port={};Database={DATABASE_NAME};User ID={};Password={};Old Guids=true;SslMode=None;\"",
            db.url, db.port, db.username, db.password,
        ),
        (None, Some(password)) => format!(
            "\"Data Source={DATABASE_HOST};Port={DATABASE_PORT};Database={DATABASE_NAME};User ID={DATABASE_USER};Password={password};Old Guids=true;SslMode=None;\"",
        ),
        _ => bail!("Invalid database configuration"),
    };

    for filename in [ROBUST_INI, OPENSIM_INI] {
        let ini = opensim_path.join(filename);

        update_ini(&ini, |lines| {
            upsert_ini_key(
                lines,
                "DatabaseService",
                "StorageProvider",
                "\"OpenSim.Data.MySQL.dll\"",
            );
            upsert_ini_key(
                lines,
                "DatabaseService",
                "ConnectionString",
                &connection_string,
            );

            // Robust service sections override [DatabaseService]; the HG
            // example ships several with uncommented SQLite providers.
            if filename == ROBUST_INI {
                for section in ROBUST_SERVICES {
                    upsert_ini_key(
                        lines,
                        section,
                        "StorageProvider",
                        "\"OpenSim.Data.MySQL.dll\"",
                    );
                    upsert_ini_key(lines, section, "ConnectionString", &connection_string);
                }
            }
        })?;
    }

    Ok(managed_password)
}
fn generate_password() -> String {
    rand::rng()
        .sample_iter(&Alphanumeric)
        .take(32)
        .map(char::from)
        .collect()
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

fn update_ini_setting(path: &Path, section: &str, key: &str, value: &str) -> Result<()> {
    update_ini(path, |lines| {
        upsert_ini_key(lines, section, key, value);
    })
}

fn update_ini(path: &Path, update: impl FnOnce(&mut Vec<String>)) -> Result<()> {
    let contents =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;

    let mut lines: Vec<String> = contents.lines().map(String::from).collect();

    update(&mut lines);

    let updated = lines.join("\n") + "\n";

    if updated == contents {
        return Ok(());
    }

    backup_ini(path)?;

    fs::write(path, updated).with_context(|| format!("Failed to update {}", path.display()))?;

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
            lines.push(String::new());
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
                .is_some_and(|(existing, _)| existing.trim().eq_ignore_ascii_case(key));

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

fn backup_ini(path: &Path) -> Result<()> {
    let backup = path.with_extension(format!(
        "{}.bak",
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
    ));

    if !backup.exists() {
        fs::copy(path, &backup).with_context(|| format!("Failed to back up {}", path.display()))?;
    }

    Ok(())
}

fn set_robust_log_level(opensim_path: &Path, level: &str) -> Result<()> {
    let config = ["Robust.dll.config", "Robust.exe.config"]
        .iter()
        .map(|name| opensim_path.join(name))
        .find(|path| path.is_file())
        .with_context(|| {
            format!(
                "Neither Robust.dll.config nor Robust.exe.config found in {}",
                opensim_path.display()
            )
        })?;

    update_file(&config, |contents| replace_root_level(contents, level))
}

fn update_file(path: &Path, update: impl FnOnce(&str) -> String) -> Result<()> {
    let contents =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;

    let updated = update(&contents);

    if updated == contents {
        return Ok(());
    }

    backup_ini(path)?;

    fs::write(path, updated).with_context(|| format!("Failed to update {}", path.display()))?;

    Ok(())
}

fn replace_root_level(contents: &str, level: &str) -> String {
    let mut result = String::with_capacity(contents.len());

    let mut in_root = false;
    let mut depth = 0;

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

pub fn initialize_opensim(
    opensim_paths: &OpensimPaths,
    external_db: Option<&SimDatabase>,
    db_password: Option<&String>,
) -> Result<OpenSimProcesses> {
    let bin_path = &opensim_paths.bin_path;

    if !bin_path.is_dir() {
        bail!("OpenSim directory does not exist: {}", bin_path.display());
    }

    let managed_database = match (external_db, db_password) {
        // external DB, or already-configured DB. don't spawn a db
        (Some(_), _) | (None, None) => None,

        // no external DB and we have a generated password: spawn MariaDB
        (None, Some(password)) => {
            let database_path = opensim_paths
                .database_path
                .as_deref()
                .context("Managed database path is not configured")?;

            let db = initialize_database(database_path, password)?;
            log::info!("MariaDB socket: {}", db.socket.display());
            log::info!("MariaDB PID: {}", db.child.id());
            Some(db)
        }
    };

    let log_dir = bin_path.join("logs");
    fs::create_dir_all(&log_dir).context("Failed to create OpenSim log directory")?;

    let robust_log = open_log(&log_dir.join("robust.log"))?;
    let robust_stderr = robust_log.try_clone()?;

    let opensim_log = open_log(&log_dir.join("opensim.log"))?;
    let opensim_stderr = opensim_log.try_clone()?;

    let robust = Command::new("dotnet")
        .arg("Robust.dll")
        .current_dir(bin_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(robust_log))
        .stderr(Stdio::from(robust_stderr))
        .spawn()
        .context("Failed to start ROBUST")?;

    let opensim = match Command::new("./opensim.sh")
        .current_dir(bin_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(opensim_log))
        .stderr(Stdio::from(opensim_stderr))
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            stop_process(robust);

            return Err(error).context("Failed to start OpenSim simulator");
        }
    };

    Ok(OpenSimProcesses {
        _database: managed_database,
        _robust: robust,
        _opensim: opensim,
    })
}

fn open_log(path: &Path) -> Result<fs::File> {
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .with_context(|| format!("Failed to open log file {}", path.display()))
}

fn stop_process(mut child: Child) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }

    let _ = child.wait();
}

pub struct ManagedDatabase {
    child: Child,
    socket: PathBuf,
    username: String,
    password: String,
}

impl ManagedDatabase {
    pub fn as_sim_database(&self) -> SimDatabase {
        SimDatabase {
            url: DATABASE_HOST.to_string(),
            port: DATABASE_PORT,
            username: self.username.clone(),
            password: self.password.clone(),
        }
    }
}

impl Drop for ManagedDatabase {
    fn drop(&mut self) {
        let running = match self.child.try_wait() {
            Ok(Some(_)) => false,
            Ok(None) | Err(_) => true,
        };

        if running {
            let _ = Command::new("mariadb-admin")
                .arg(format!("--socket={}", self.socket.display()))
                .arg("--user=root")
                .arg("shutdown")
                .status();
        }

        if running && self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }

        let _ = self.child.wait();
    }
}
fn find_program(names: &[&str]) -> Result<PathBuf> {
    let paths = std::env::var_os("PATH").context("PATH environment variable is not set")?;

    for directory in std::env::split_paths(&paths) {
        for name in names {
            let candidate = directory.join(name);

            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    bail!(
        "Could not find any of the required executables: {}",
        names.join(", ")
    )
}
pub fn initialize_database(database_path: &Path, password: &str) -> Result<ManagedDatabase> {
    let data_dir = database_path.join("data");
    let run_dir = database_path.join("run");
    let log_dir = database_path.join("logs");

    for directory in [&data_dir, &run_dir, &log_dir] {
        fs::create_dir_all(directory)
            .with_context(|| format!("Failed to create {}", directory.display()))?;
    }

    let socket = run_dir.join("mariadb.sock");
    let pid_file = run_dir.join("mariadb.pid");
    let error_log = log_dir.join("mariadb.log");

    initialize_mariadb_data(&data_dir)?;

    // Find the actual MariaDB server, not the mariadb client.
    let server = find_program(&["mariadbd", "mysqld"])?;

    log::info!("Starting MariaDB server: {}", server.display());

    let child = Command::new(&server)
        .arg("--no-defaults")
        .arg(format!("--datadir={}", data_dir.display()))
        .arg(format!("--socket={}", socket.display()))
        .arg(format!("--pid-file={}", pid_file.display()))
        .arg(format!("--log-error={}", error_log.display()))
        .arg("--bind-address=127.0.0.1")
        .arg(format!("--port={DATABASE_PORT}"))
        .arg("--skip-name-resolve")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("Failed to start MariaDB server: {}", server.display()))?;

    let mut database = ManagedDatabase {
        child,
        socket,
        username: DATABASE_USER.to_string(),
        password: password.to_string(),
    };

    wait_for_database(&mut database)?;
    configure_database(&database)?;

    Ok(database)
}

fn initialize_mariadb_data(data_dir: &Path) -> Result<()> {
    if data_dir.join("mysql").is_dir() {
        return Ok(());
    }

    let installer = find_program(&["mariadb-install-db", "mysql_install_db"])?;

    let output = Command::new(&installer)
        .arg("--no-defaults")
        .arg(format!("--datadir={}", data_dir.display()))
        .arg("--auth-root-authentication-method=normal")
        .arg("--skip-test-db")
        .output()
        .with_context(|| {
            format!(
                "Failed to execute MariaDB installer: {}",
                installer.display()
            )
        })?;

    if !output.status.success() {
        bail!(
            "MariaDB initialization failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    Ok(())
}

fn wait_for_database(database: &mut ManagedDatabase) -> Result<()> {
    let start = Instant::now();

    loop {
        if database.child.try_wait()?.is_some() {
            bail!("MariaDB exited during startup");
        }
        let admin = find_program(&["mariadb-admin", "mysqladmin"])?;
        let ready = Command::new(admin)
            .arg(format!("--socket={}", database.socket.display()))
            .arg("--user=root")
            .arg("ping")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());

        if ready {
            return Ok(());
        }

        if start.elapsed() >= DATABASE_START_TIMEOUT {
            bail!("MariaDB did not become ready within 30 seconds");
        }

        thread::sleep(DATABASE_POLL_INTERVAL);
    }
}

fn configure_database(database: &ManagedDatabase) -> Result<()> {
    let client = find_program(&["mariadb", "mysql"])?;

    let sql = format!(
        "
        CREATE DATABASE IF NOT EXISTS {DATABASE_NAME};

        CREATE USER IF NOT EXISTS '{DATABASE_USER}'@'{DATABASE_HOST}'
        IDENTIFIED BY '{password}';

        ALTER USER '{DATABASE_USER}'@'{DATABASE_HOST}'
        IDENTIFIED BY '{password}';

        GRANT ALL PRIVILEGES ON {DATABASE_NAME}.*
        TO '{DATABASE_USER}'@'{DATABASE_HOST}';

        FLUSH PRIVILEGES;
        ",
        password = database.password,
    );

    let status = Command::new(client)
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
