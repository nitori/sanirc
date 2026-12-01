//! What the server is told at start: its name, the network, the MOTD and limits.

use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// The server's name, the source of its own lines (`irc.example.org`).
    pub name: String,
    /// `NETWORK` in ISUPPORT and the welcome message.
    pub network: String,
    /// Shown in `002`, `004`, WHOIS, VERSION and INFO: `sanircd-<major>.<minor>`.
    pub version: String,
    /// Message of the day, one entry per line. Empty: `422 ERR_NOMOTD`.
    pub motd: Vec<String>,
    /// When the server started (Unix seconds), for `003`.
    pub created_unix: i64,
    pub limits: Limits,
    /// Who may become an operator (`OPER`).
    pub opers: Vec<OperConfig>,
    pub connections: ConnectionLimits,
    /// What ADMIN shows.
    pub admin: AdminInfo,
    /// Makes host cloaks (user mode `+x`); `None`: no cloaking, `+x` is
    /// unknown.
    pub cloak: Option<crate::cloak::Cloaker>,
}

/// User modes set on every new connection at once (the moment it exists,
/// so its host is never shown uncloaked).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConnectModes {
    /// `+i`.
    pub invisible: bool,
    /// `+x` (needs a [`ServerConfig::cloak`]).
    pub cloaked: bool,
}

/// What ADMIN shows; all optional.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdminInfo {
    pub location: Option<String>,
    pub organisation: Option<String>,
    pub email: Option<String>,
}

impl AdminInfo {
    pub fn is_empty(&self) -> bool {
        self.location.is_none() && self.organisation.is_none() && self.email.is_none()
    }
}

/// New connections: limits per address (IPv6 addresses count per network
/// prefix), the host name lookup, the user modes they start with.
#[derive(Clone, Debug)]
pub struct ConnectionLimits {
    /// User modes every connection has from the start, before registration.
    pub user_modes: ConnectModes,
    /// Open at once from one address.
    pub per_ip: usize,
    /// New ones from one address per minute.
    pub per_ip_per_minute: usize,
    /// IPv6 addresses in one network of this length count as one.
    pub ipv6_prefix: u8,
    /// Addresses that skip these limits and K-lines.
    pub exempt: Vec<crate::mask::HostMask>,
    /// Look up each address's host name (reverse DNS, confirmed forward) before
    /// registration. Off here; the server binary turns it on from its config.
    pub resolve_hosts: bool,
    /// How long registration waits for the lookup.
    pub resolve_timeout: Duration,
}

impl Default for ConnectionLimits {
    fn default() -> Self {
        let local = |ip: &str| crate::mask::HostMask::parse(ip).expect("valid address");
        Self {
            user_modes: ConnectModes::default(),
            per_ip: 5,
            per_ip_per_minute: 10,
            ipv6_prefix: 64,
            exempt: vec![local("127.0.0.1"), local("::1")],
            resolve_hosts: false,
            resolve_timeout: Duration::from_secs(5),
        }
    }
}

/// An operator entry: `OPER <name> <password>` from a matching host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperConfig {
    pub name: String,
    /// argon2 PHC string (`$argon2id$…`).
    pub password_hash: String,
    /// `user@host` masks the operator may connect from; none: the entry
    /// can't be used.
    pub hosts: Vec<crate::mask::Mask>,
}

/// A server ban: connections whose `user@host` matches are refused.
#[derive(Clone, Debug)]
pub struct Kline {
    /// A `user@host` mask (nick `*`); its `userhost()` text is the key.
    pub mask: crate::mask::Mask,
    pub reason: String,
    pub set_by: String,
    /// Unix seconds.
    pub set_at: i64,
    /// Unix seconds; `None`: permanent.
    pub expires: Option<i64>,
}

impl Kline {
    pub fn expired(&self, now_unix: i64) -> bool {
        self.expires.is_some_and(|e| e <= now_unix)
    }
}

/// A change to the saved K-lines.
#[derive(Clone, Debug)]
pub enum BanChange {
    /// Add, or replace the one with the same mask.
    Add(Kline),
    /// Remove the K-line with this `user@host` text.
    Remove(String),
}

/// Saves K-line changes (in a job, off the core thread); given by the binary
/// with [`Server::set_bans`](crate::Server::set_bans).
pub type BanStore = Arc<dyn Fn(BanChange) -> Result<(), String> + Send + Sync>;

/// What `REHASH` applies from the reloaded configuration.
#[derive(Clone, Debug)]
pub struct Reload {
    pub motd: Vec<String>,
    pub limits: Limits,
    pub opers: Vec<OperConfig>,
    pub connections: ConnectionLimits,
    pub admin: AdminInfo,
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
            // Without the patch version: a patch release fixing a known
            // weakness isn't advertised to clients.
            version: concat!(
                "sanircd-",
                env!("CARGO_PKG_VERSION_MAJOR"),
                ".",
                env!("CARGO_PKG_VERSION_MINOR")
            )
            .into(),
            motd: Vec::new(),
            created_unix,
            limits: Limits::default(),
            opers: Vec::new(),
            connections: ConnectionLimits::default(),
            admin: AdminInfo::default(),
            cloak: None,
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
    /// Nicks one user may MONITOR.
    pub monitor: usize,
    /// Entries kept for WHOWAS.
    pub whowas: usize,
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
            monitor: 100,
            whowas: 1000,
            registration_timeout: Duration::from_secs(60),
            ping_interval: Duration::from_secs(120),
            ping_timeout: Duration::from_secs(120),
        }
    }
}
