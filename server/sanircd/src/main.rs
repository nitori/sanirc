//! sanircd — IRC server.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

use clap::Parser;
use sanircd_core::{Server, ServerConfig};

#[derive(Parser)]
#[command(version, about = "sanircd, an IRC server")]
struct Args {
    /// Address to listen on, plaintext (repeatable).
    #[arg(long, default_value = "127.0.0.1:6667")]
    listen: Vec<SocketAddr>,
    /// The server's name, the source of its messages.
    #[arg(long, default_value = "irc.localhost", value_parser = token)]
    name: String,
    /// The network's name, shown to clients.
    #[arg(long, default_value = "Local", value_parser = token)]
    network: String,
    /// A text file with the message of the day.
    #[arg(long)]
    motd: Option<PathBuf>,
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
    let created = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut config = ServerConfig::new(args.name, args.network, created);
    config.motd = motd;

    let listeners = match sanircd_net::bind(&args.listen).await {
        Ok(l) => l,
        Err(e) => {
            log::error!("can't listen: {e}");
            return ExitCode::FAILURE;
        }
    };
    for addr in listeners.local_addrs().unwrap_or_default() {
        log::info!("listening on {addr}");
    }
    log::info!("{} ({}) ready", config.name, config.version);
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    listeners.serve(Server::new(config), shutdown).await;
    ExitCode::SUCCESS
}
