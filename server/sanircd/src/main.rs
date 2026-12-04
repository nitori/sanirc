//! sanircd — IRC server.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use clap::Parser;
use sanircd_config::{Config, MotdSection, TlsSection};
use sanircd_core::cloak::Cloaker;
use sanircd_core::password::{self, HashCost};
use sanircd_core::{
    AdminInfo, BanChange, BanStore, ConnectModes, ConnectionLimits, HostMask, Kline, Limits, Mask,
    OperConfig, Reload, Reloader, Server, ServerConfig,
};
use sanircd_services::{Services, ServicesConfig};
use sanircd_store::{KlineRecord, Store};

/// The settings come from the config file (`sanircd.toml`, see
/// `sanircd.example.toml`); the flags override single settings in it.
#[derive(Clone, Parser)]
#[command(version, about = "sanircd, an IRC server")]
struct Args {
    /// Read a password from stdin, print its argon2 hash (for an [[oper]]
    /// entry's password) and exit.
    #[arg(long)]
    hash_password: bool,
    /// Print a random key for [cloak] key and exit.
    #[arg(long)]
    gen_cloak_key: bool,
    /// The config file. Default: sanircd.toml in the working directory, if
    /// there is one (otherwise the defaults are used).
    #[arg(long)]
    config: Option<PathBuf>,
    /// Address to listen on, plaintext (repeatable). Overrides [listen] plain.
    #[arg(long)]
    listen: Vec<SocketAddr>,
    /// Address to listen on with TLS (repeatable). Overrides [listen] tls.
    #[arg(long)]
    tls_listen: Vec<SocketAddr>,
    /// The TLS certificate (PEM). Overrides [tls] cert.
    #[arg(long)]
    tls_cert: Option<PathBuf>,
    /// The TLS certificate's private key (PEM). Overrides [tls] key.
    #[arg(long)]
    tls_key: Option<PathBuf>,
    /// The server's name. Overrides [server] name.
    #[arg(long, value_parser = token)]
    name: Option<String>,
    /// The network's name. Overrides [server] network.
    #[arg(long, value_parser = token)]
    network: Option<String>,
    /// A text file with the message of the day. Overrides [motd].
    #[arg(long)]
    motd: Option<PathBuf>,
    /// The services database. Overrides [services] db.
    #[arg(long)]
    db: Option<PathBuf>,
    /// How much to log: off, error, warn, info, debug or trace; per module
    /// too, e.g. `warn,sanircd_net=debug`. Wins over `$SANIRCD_LOG` and
    /// [log] level.
    #[arg(long, value_parser = log_spec)]
    log_level: Option<String>,
}

fn log_spec(s: &str) -> Result<String, String> {
    flexi_logger::LogSpecification::parse(s)
        .map(|_| s.to_string())
        .map_err(|e| e.to_string())
}

fn token(s: &str) -> Result<String, String> {
    if sanircd_config::is_token(s) {
        Ok(s.to_string())
    } else {
        Err("use letters, digits, '.', '-' and '_' only".into())
    }
}

/// The config file named with `--config`, else `sanircd.toml` if it exists,
/// else the defaults. Also returns the file used.
fn load_config(args: &Args) -> Result<(Config, Option<PathBuf>), String> {
    let path = match &args.config {
        Some(path) => path.clone(),
        None => {
            let default = PathBuf::from(sanircd_config::DEFAULT_PATH);
            if !default.exists() {
                return Ok((Config::default(), None));
            }
            default
        }
    };
    let config = Config::load(&path).map_err(|e| e.to_string())?;
    if let Some(level) = &config.log.level {
        log_spec(level).map_err(|e| format!("{}: [log] level: {e}", path.display()))?;
    }
    Ok((config, Some(path)))
}

/// Flags given on the command line replace the file's settings.
fn apply_flags(config: &mut Config, args: &Args, dir: &Path) {
    if !args.listen.is_empty() {
        config.listen.plain = args.listen.clone();
    }
    if !args.tls_listen.is_empty() {
        config.listen.tls = Some(args.tls_listen.clone());
    }
    if args.tls_cert.is_some() || args.tls_key.is_some() {
        let (cert, key) = match &config.tls {
            Some(tls) => (tls.cert.clone(), tls.key.clone()),
            None => default_tls_files(dir),
        };
        config.tls = Some(TlsSection {
            cert: args.tls_cert.clone().unwrap_or(cert),
            key: args.tls_key.clone().unwrap_or(key),
        });
    }
    if let Some(name) = &args.name {
        config.server.name = name.clone();
    }
    if let Some(network) = &args.network {
        config.server.network = network.clone();
    }
    if let Some(motd) = &args.motd {
        config.motd = Some(MotdSection {
            file: Some(motd.clone()),
            text: None,
        });
    }
    if let Some(db) = &args.db {
        config.services.db = db.clone();
    }
}

fn default_tls_files(dir: &Path) -> (PathBuf, PathBuf) {
    (dir.join("sanircd-cert.pem"), dir.join("sanircd-key.pem"))
}

/// The TLS listeners and their certificate. Without anything TLS-related in
/// the config or on the command line, TLS runs on 127.0.0.1:6697 if
/// `sanircd-cert.pem` and `sanircd-key.pem` are there, and is skipped with a
/// warning if not. Asked for explicitly, a missing or bad certificate is an
/// error. `None`: don't start.
fn tls_setup(
    config: &Config,
    dir: &Path,
) -> Option<(Vec<SocketAddr>, Option<sanircd_net::TlsConfig>)> {
    let explicit = config.tls.is_some() || config.listen.tls.is_some();
    let addrs = config
        .listen
        .tls
        .clone()
        .unwrap_or_else(|| vec![SocketAddr::from(([127, 0, 0, 1], 6697))]);
    if addrs.is_empty() {
        return Some((Vec::new(), None));
    }
    let (cert, key) = match &config.tls {
        Some(tls) => (tls.cert.clone(), tls.key.clone()),
        None => default_tls_files(dir),
    };
    if !explicit {
        for path in [&cert, &key] {
            if !path.exists() {
                log::warn!(
                    "no TLS listener: {} not found (see [tls] in the config, or --tls-cert)",
                    path.display()
                );
                return Some((Vec::new(), None));
            }
        }
    }
    // Client certificates are only asked for while services use them.
    let client_certs = config.services.max_certs > 0;
    match sanircd_net::load_tls(&cert, &key, client_certs) {
        Ok(tls) => {
            log::info!(
                "TLS certificate {}: SHA-256 {}",
                cert.display(),
                tls.fingerprint
            );
            Some((addrs, Some(tls)))
        }
        Err(e) => {
            log::error!("can't load the TLS certificate: {e}");
            None
        }
    }
}

/// The `[[oper]]` entries, for the core.
fn opers(config: &Config) -> Result<Vec<OperConfig>, String> {
    config
        .opers
        .iter()
        .map(|o| {
            let hosts = o
                .hosts
                .iter()
                .map(|h| Mask::parse_userhost(h))
                .collect::<Result<_, _>>()
                .map_err(|e| format!("[[oper]] {} hosts: {e}", o.name))?;
            Ok(OperConfig {
                name: o.name.clone(),
                password_hash: o.password.clone(),
                hosts,
            })
        })
        .collect()
}

/// `[admin]`, for the core (empty values count as unset).
fn admin(config: &Config) -> AdminInfo {
    let set = |v: &Option<String>| v.clone().filter(|s| !s.trim().is_empty());
    AdminInfo {
        location: set(&config.admin.location),
        organisation: set(&config.admin.organisation),
        email: set(&config.admin.email),
    }
}

/// `[connections]`, for the core.
fn connections(config: &Config) -> Result<ConnectionLimits, String> {
    let c = &config.connections;
    let exempt = c
        .exempt
        .iter()
        .map(|e| HostMask::parse(e))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("[connections] exempt: {e}"))?;
    let (invisible, cloaked) = c
        .modes()
        .ok_or_else(|| format!("[connections] user_modes {:?}", c.user_modes))?;
    Ok(ConnectionLimits {
        user_modes: ConnectModes { invisible, cloaked },
        per_ip: c.per_ip,
        per_ip_per_minute: c.per_ip_per_minute,
        ipv6_prefix: c.ipv6_prefix,
        exempt,
        resolve_hosts: c.resolve_hosts,
        resolve_timeout: Duration::from_secs(c.resolve_timeout),
    })
}

/// The saved K-lines that are still in force; ones whose mask can't be read
/// any more are skipped with a warning.
fn klines(records: Vec<KlineRecord>, now: i64) -> Vec<Kline> {
    records
        .into_iter()
        .filter_map(|r| match Mask::parse_userhost(&r.mask) {
            Ok(mask) => Some(Kline {
                mask,
                reason: r.reason,
                set_by: r.set_by,
                set_at: r.set_at,
                expires: r.expires,
            }),
            Err(e) => {
                log::warn!("skipping the saved K-line {}: {e}", r.mask);
                None
            }
        })
        .filter(|k| !k.expired(now))
        .collect()
}

/// K-line changes go to the services database.
fn ban_store(store: Store) -> BanStore {
    Arc::new(move |change| {
        let result = match change {
            BanChange::Add(k) => store.add_kline(KlineRecord {
                mask: k.mask.userhost(),
                reason: k.reason,
                set_by: k.set_by,
                set_at: k.set_at,
                expires: k.expires,
            }),
            // Already gone is fine (e.g. it expired and was removed twice).
            BanChange::Remove(mask) => match store.remove_kline(&mask) {
                Err(sanircd_store::StoreError::NotFound) => Ok(()),
                other => other,
            },
        };
        result.map_err(|e| e.to_string())
    })
}

/// How REHASH reads the configuration again: the same file and flags as at
/// startup. What can change while running is applied (MOTD, limits,
/// operators); other changes are reported as needing a restart.
fn reloader(args: Args, startup: Config) -> Reloader {
    Arc::new(move || {
        let (mut fresh, path) = load_config(&args)?;
        let dir = path
            .as_deref()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        apply_flags(&mut fresh, &args, &dir);
        let motd = fresh.motd_lines().map_err(|e| e.to_string())?;
        if let Some(problem) = fresh.cloak_problem() {
            return Err(problem);
        }
        let restart_needed = [
            ("[server]", fresh.server != startup.server),
            ("[listen]", fresh.listen != startup.listen),
            ("[tls]", fresh.tls != startup.tls),
            ("[cloak]", fresh.cloak != startup.cloak),
            ("[services]", fresh.services != startup.services),
            ("[log]", fresh.log != startup.log),
        ]
        .into_iter()
        .filter(|(_, changed)| *changed)
        .map(|(section, _)| section.to_string())
        .collect();
        for oper in fresh.opers.iter().filter(|o| o.hosts.is_empty()) {
            log::warn!("[[oper]] {}: no hosts, so it can't be used", oper.name);
        }
        Ok(Reload {
            motd,
            limits: limits(&fresh),
            opers: opers(&fresh)?,
            connections: connections(&fresh)?,
            admin: admin(&fresh),
            restart_needed,
        })
    })
}

/// `--hash-password`: one line from stdin, its hash to stdout.
fn hash_password() -> ExitCode {
    use std::io::{BufRead, IsTerminal, Write};
    if std::io::stdin().is_terminal() {
        eprint!("Password (shown as you type): ");
        let _ = std::io::stderr().flush();
    }
    let mut line = String::new();
    if let Err(e) = std::io::stdin().lock().read_line(&mut line) {
        eprintln!("sanircd: {e}");
        return ExitCode::FAILURE;
    }
    let password = line.trim_end_matches(['\r', '\n']);
    if password.is_empty() {
        eprintln!("sanircd: no password given");
        return ExitCode::FAILURE;
    }
    println!("{}", password::hash(password, HashCost::Default));
    ExitCode::SUCCESS
}

/// The config's `[limits]` over the defaults.
fn limits(config: &Config) -> Limits {
    let l = &config.limits;
    let d = Limits::default();
    let secs = |v: Option<u64>, default: Duration| v.map_or(default, Duration::from_secs);
    Limits {
        nick_len: l.nick_len.unwrap_or(d.nick_len),
        user_len: l.user_len.unwrap_or(d.user_len),
        channel_len: l.channel_len.unwrap_or(d.channel_len),
        topic_len: l.topic_len.unwrap_or(d.topic_len),
        kick_len: l.kick_len.unwrap_or(d.kick_len),
        away_len: l.away_len.unwrap_or(d.away_len),
        realname_len: l.realname_len.unwrap_or(d.realname_len),
        channels_per_client: l.channels_per_client.unwrap_or(d.channels_per_client),
        max_list: l.max_list.unwrap_or(d.max_list),
        modes_per_command: l.modes_per_command.unwrap_or(d.modes_per_command),
        max_targets: l.max_targets.unwrap_or(d.max_targets),
        monitor: l.monitor.unwrap_or(d.monitor),
        whowas: l.whowas.unwrap_or(d.whowas),
        registration_timeout: secs(l.registration_timeout, d.registration_timeout),
        ping_interval: secs(l.ping_interval, d.ping_interval),
        ping_timeout: secs(l.ping_timeout, d.ping_timeout),
    }
}

/// Log to stderr. Level from `--log-level`, else `$SANIRCD_LOG`, else the
/// config's `[log] level`, else `info`.
fn start_log(flag: Option<&str>, config: Option<&str>) -> Option<flexi_logger::LoggerHandle> {
    let spec = match flag {
        Some(l) => l.to_string(),
        None => std::env::var("SANIRCD_LOG")
            .ok()
            .or_else(|| config.map(String::from))
            .unwrap_or_else(|| "info".into()),
    };
    flexi_logger::Logger::try_with_str(&spec)
        .or_else(|_| flexi_logger::Logger::try_with_str("info"))
        .ok()?
        .log_to_stderr()
        .format(flexi_logger::detailed_format)
        .start()
        .ok()
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    if args.hash_password {
        return hash_password();
    }
    if args.gen_cloak_key {
        println!("{}", sanircd_core::cloak::generate_key());
        return ExitCode::SUCCESS;
    }
    // Before logging starts: its level may come from the file.
    let (mut config, config_path) = match load_config(&args) {
        Ok(loaded) => loaded,
        Err(e) => {
            eprintln!("sanircd: {e}");
            return ExitCode::FAILURE;
        }
    };
    let dir = config_path
        .as_deref()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    apply_flags(&mut config, &args, &dir);
    let _log = start_log(args.log_level.as_deref(), config.log.level.as_deref());
    match &config_path {
        Some(path) => log::info!("config {}", path.display()),
        None => log::info!(
            "no {} here: using the defaults (see sanircd.example.toml)",
            sanircd_config::DEFAULT_PATH
        ),
    }

    let motd = match config.motd_lines() {
        Ok(lines) => lines,
        Err(e) => {
            log::error!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(problem) = config.cloak_problem() {
        log::error!("{problem}");
        return ExitCode::FAILURE;
    }
    // A bad certificate stops the start before anything else happens.
    let Some((tls_addrs, tls)) = tls_setup(&config, &dir) else {
        return ExitCode::FAILURE;
    };
    let created = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut server_config = ServerConfig::new(
        config.server.name.clone(),
        config.server.network.clone(),
        created,
    );
    server_config.motd = motd;
    server_config.limits = limits(&config);
    server_config.admin = admin(&config);
    server_config.cloak = config
        .cloak
        .key
        .as_deref()
        .map(|key| Cloaker::new(key, &config.cloak.ip_suffix));
    match (opers(&config), connections(&config)) {
        (Ok(opers), Ok(limits)) => {
            server_config.opers = opers;
            server_config.connections = limits;
        }
        (Err(e), _) | (_, Err(e)) => {
            log::error!("{e}");
            return ExitCode::FAILURE;
        }
    }
    for oper in config.opers.iter().filter(|o| o.hosts.is_empty()) {
        log::warn!(
            "[[oper]] {}: no hosts, so it can't be used (\"*@*\" allows any host)",
            oper.name
        );
    }

    // All services state is loaded before the server listens, so ranks and
    // accounts are right from the first client on.
    let db = &config.services.db;
    let (store, mut snapshot) = match Store::open(db) {
        Ok(opened) => opened,
        Err(e) => {
            log::error!("can't open the database {}: {e}", db.display());
            return ExitCode::FAILURE;
        }
    };
    let saved_klines = klines(std::mem::take(&mut snapshot.klines), created);
    log::info!(
        "database {}: {} accounts, {} registered channels, {} K-lines",
        db.display(),
        snapshot.accounts.len(),
        snapshot.channels.len(),
        saved_klines.len()
    );
    let services_config = ServicesConfig {
        guard_delay: Duration::from_secs(config.services.guard_delay),
        max_failed_logins: config.services.max_failed_logins,
        min_password_len: config.services.min_password_len,
        max_certs: config.services.max_certs,
        ..ServicesConfig::default()
    };
    let services = Services::new(services_config, store.clone(), snapshot);
    let mut server = match Server::with_modules(server_config, vec![Box::new(services)]) {
        Ok(server) => server,
        Err(e) => {
            log::error!("can't set up the server: {e}");
            return ExitCode::FAILURE;
        }
    };
    let file = config_path.as_ref().map_or_else(
        || sanircd_config::DEFAULT_PATH.to_string(),
        |p| p.display().to_string(),
    );
    server.set_reloader(file, reloader(args.clone(), config.clone()));
    server.set_bans(saved_klines, ban_store(store.clone()));

    let listeners = match sanircd_net::bind(&config.listen.plain, &tls_addrs, tls.as_ref()).await {
        Ok(l) => l,
        Err(e) => {
            log::error!("can't listen: {e}");
            return ExitCode::FAILURE;
        }
    };
    for (addr, tls) in listeners.local_addrs().unwrap_or_default() {
        let how = if tls { "TLS" } else { "plaintext" };
        log::info!("listening on {addr} ({how})");
    }
    // The full version only here; clients see major.minor.
    log::info!(
        "{} (sanircd {}) ready",
        server.config().name,
        env!("CARGO_PKG_VERSION")
    );
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    listeners.serve(server, shutdown).await;
    // Writes nobody waited for (last-seen times) go out before exiting.
    if let Err(e) = store.flush() {
        log::error!("database: {e}");
    }
    ExitCode::SUCCESS
}
