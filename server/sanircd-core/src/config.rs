//! What the server is told at start: its name, the network, the MOTD and limits.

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
}

impl ServerConfig {
    pub fn new(name: impl Into<String>, network: impl Into<String>, created_unix: i64) -> Self {
        Self {
            name: name.into(),
            network: network.into(),
            version: concat!("sanircd-", env!("CARGO_PKG_VERSION")).into(),
            motd: Vec::new(),
            created_unix,
            limits: Limits::default(),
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
