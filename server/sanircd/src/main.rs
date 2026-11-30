//! sanircd — IRC server.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

use clap::Parser;
use sanircd_core::{Server, ServerConfig};
use sanircd_services::{Services, ServicesConfig};
use sanircd_store::Store;

#[derive(Parser)]
#[command(version, about = "sanircd, an IRC server")]
struct Args {
    /// Address to listen on, plaintext (repeatable).
    #[arg(long, default_value = "127.0.0.1:6667")]
    listen: Vec<SocketAddr>,
    /// Address to listen on with TLS (repeatable). Default 127.0.0.1:6697,
    /// if the certificate files are there.
    #[arg(long)]
    tls_listen: Vec<SocketAddr>,
    /// The TLS certificate (PEM: the server's certificate, then any
    /// intermediates). Default `sanircd-cert.pem`.
    #[arg(long)]
    tls_cert: Option<PathBuf>,
    /// The TLS certificate's private key (PEM). Default `sanircd-key.pem`.
    #[arg(long)]
    tls_key: Option<PathBuf>,
    /// The server's name, the source of its messages.
    #[arg(long, default_value = "irc.localhost", value_parser = token)]
    name: String,
    /// The network's name, shown to clients.
    #[arg(long, default_value = "Local", value_parser = token)]
    network: String,
    /// A text file with the message of the day.
    #[arg(long)]
    motd: Option<PathBuf>,
    /// The services database (accounts); created if missing.
    #[arg(long, default_value = "sanircd.db")]
    db: PathBuf,
    /// How much to log: off, error, warn, info (default), debug or trace.
    /// Per module too, e.g. `warn,sanircd_net=debug`. Overrides
    /// `$SANIRCD_LOG`.
    #[arg(long, value_parser = log_spec)]
    log_level: Option<String>,
}

fn log_spec(s: &str) -> Result<String, String> {
    flexi_logger::LogSpecification::parse(s)
        .map(|_| s.to_string())
        .map_err(|e| e.to_string())
}

/// Names go into protocol lines: letters, digits, `.`, `-` and `_` only.
fn token(s: &str) -> Result<String, String> {
    let ok = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(s.to_string())
    } else {
        Err("use letters, digits, '.', '-' and '_' only".into())
    }
}

/// The TLS listeners and their certificate. With nothing TLS-related on the
/// command line, TLS runs on 127.0.0.1:6697 if `sanircd-cert.pem` and
/// `sanircd-key.pem` are there, and is skipped with a warning if not. Asked
/// for explicitly, a missing or bad certificate is an error. `None`: don't
/// start.
fn tls_setup(args: &Args) -> Option<(Vec<SocketAddr>, Option<sanircd_net::TlsConfig>)> {
    let explicit = !args.tls_listen.is_empty() || args.tls_cert.is_some() || args.tls_key.is_some();
    let cert = args
        .tls_cert
        .clone()
        .unwrap_or_else(|| "sanircd-cert.pem".into());
    let key = args
        .tls_key
        .clone()
        .unwrap_or_else(|| "sanircd-key.pem".into());
    let addrs = if args.tls_listen.is_empty() {
        vec![SocketAddr::from(([127, 0, 0, 1], 6697))]
    } else {
        args.tls_listen.clone()
    };
    if !explicit {
        for path in [&cert, &key] {
            if !path.exists() {
                log::warn!(
                    "no TLS listener: {} not found (see --tls-cert and --tls-key)",
                    path.display()
                );
                return Some((Vec::new(), None));
            }
        }
    }
    match sanircd_net::load_tls(&cert, &key) {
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

/// Log to stderr. Level from `--log-level`, else `$SANIRCD_LOG` (e.g.
/// `debug`, `sanircd_net=debug`), else `info`.
fn start_log(level: Option<&str>) -> Option<flexi_logger::LoggerHandle> {
    let spec = match level {
        Some(l) => l.to_string(),
        None => std::env::var("SANIRCD_LOG").unwrap_or_else(|_| "info".into()),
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
    let _log = start_log(args.log_level.as_deref());

    let motd = match &args.motd {
        Some(path) => match std::fs::read_to_string(path) {
            Ok(text) => text.lines().map(String::from).collect(),
            Err(e) => {
                log::error!("can't read the MOTD {}: {e}", path.display());
                return ExitCode::FAILURE;
            }
        },
        None => Vec::new(),
    };
    // A bad certificate stops the start before anything else happens.
    let Some((tls_addrs, tls)) = tls_setup(&args) else {
        return ExitCode::FAILURE;
    };
    let created = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut config = ServerConfig::new(args.name, args.network, created);
    config.motd = motd;

    // All services state is loaded before the server listens, so ranks and
    // accounts are right from the first client on.
    let (store, snapshot) = match Store::open(&args.db) {
        Ok(opened) => opened,
        Err(e) => {
            log::error!("can't open the database {}: {e}", args.db.display());
            return ExitCode::FAILURE;
        }
    };
    log::info!(
        "database {}: {} accounts, {} registered channels",
        args.db.display(),
        snapshot.accounts.len(),
        snapshot.channels.len()
    );
    let services = Services::new(ServicesConfig::default(), store.clone(), snapshot);
    let server = match Server::with_modules(config, vec![Box::new(services)]) {
        Ok(server) => server,
        Err(e) => {
            log::error!("can't set up the server: {e}");
            return ExitCode::FAILURE;
        }
    };

    let listeners = match sanircd_net::bind(&args.listen, &tls_addrs, tls.as_ref()).await {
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
    log::info!(
        "{} ({}) ready",
        server.config().name,
        server.config().version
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
