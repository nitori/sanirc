//! What the server is told at start: its name, the network, the MOTD and limits.

use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// The server's name, the source of its own lines (`irc.example.org`).
    pub name: String,
    /// `NETWORK` in ISUPPORT and the welcome message.
    pub network: String,
    /// Shown in `002`, `004` and WHOIS.
    pub version: String,
    /// Message of the day, one entry per line. Empty: `422 ERR_NOMOTD`.
    pub motd: Vec<String>,
    /// When the server started (Unix seconds), for `003`.
    pub created_unix: i64,
    pub limits: Limits,
    /// Who may become an operator (`OPER`).
    pub opers: Vec<OperConfig>,
}

/// An operator entry: `OPER <name> <password>` from a matching host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperConfig {
    pub name: String,
    /// argon2 PHC string (`$argon2id$…`).
    pub password_hash: String,
    /// `user@host` masks the operator may connect from; none: the entry
    /// can't be used.
    pub hosts: Vec<String>,
}

/// What `REHASH` applies from the reloaded configuration.
#[derive(Clone, Debug)]
pub struct Reload {
    pub motd: Vec<String>,
    pub limits: Limits,
    pub opers: Vec<OperConfig>,
    /// Settings that changed but only apply after a restart (listeners,
    /// server name, …), for the operators' notice.
    pub restart_needed: Vec<String>,
}

/// Reads the configuration again (off the core thread, as a job); given by
/// the binary with [`Server::set_reloader`](crate::Server::set_reloader).
pub type Reloader = Arc<dyn Fn() -> Result<Reload, String> + Send + Sync>;

impl ServerConfig {
    pub fn new(name: impl Into<String>, network: impl Into<String>, created_unix: i64) -> Self {
        Self {
            name: name.into(),
            network: network.into(),
            version: concat!("sanircd-", env!("CARGO_PKG_VERSION")).into(),
            motd: Vec::new(),
            created_unix,
            limits: Limits::default(),
            opers: Vec::new(),
        }
    }
}

/// Lengths and counts advertised in ISUPPORT, and the connection timers.
#[derive(Clone, Debug)]
pub struct Limits {
    pub nick_len: usize,
    pub user_len: usize,
    pub channel_len: usize,
    pub topic_len: usize,
    pub kick_len: usize,
    pub away_len: usize,
    /// The real name (`NAMELEN`).
    pub realname_len: usize,
    /// Channels one client may be in.
    pub channels_per_client: usize,
    /// Entries in a channel's ban list.
    pub max_list: usize,
    /// Modes with a parameter in one MODE command.
    pub modes_per_command: usize,
    /// Targets of one PRIVMSG or NOTICE.
    pub max_targets: usize,
    /// Time to complete registration.
    pub registration_timeout: Duration,
    /// Silence after which the server sends a PING.
    pub ping_interval: Duration,
    /// Time to answer that PING (or send anything else).
    pub ping_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            nick_len: 30,
            user_len: 10,
            channel_len: 50,
            topic_len: 390,
            kick_len: 255,
            away_len: 200,
            realname_len: 150,
            channels_per_client: 50,
            max_list: 100,
            modes_per_command: 4,
            max_targets: 4,
            registration_timeout: Duration::from_secs(60),
            ping_interval: Duration::from_secs(120),
            ping_timeout: Duration::from_secs(120),
        }
    }
}
