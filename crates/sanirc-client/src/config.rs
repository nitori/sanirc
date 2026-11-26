use std::time::Duration;

use encoding_rs::Encoding;

/// Capabilities requested when offered (M0 set).
pub const DEFAULT_CAPS: &[&str] = &[
    "multi-prefix",
    "server-time",
    "message-tags",
    "away-notify",
    "account-notify",
    "extended-join",
    "userhost-in-names",
    "chghost",
    "cap-notify",
    "batch",
];

#[derive(Clone, Copy, Debug)]
pub struct ThrottleConfig {
    /// Lines that may be sent back to back.
    pub burst: u32,
    /// Sustained rate: one line per interval.
    pub interval: Duration,
}

impl Default for ThrottleConfig {
    fn default() -> Self {
        Self {
            burst: 5,
            interval: Duration::from_secs(2),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConnectionConfig {
    pub nick: String,
    pub alt_nicks: Vec<String>,
    pub username: String,
    pub realname: String,
    /// Server password (`PASS`).
    pub password: Option<String>,
    pub wanted_caps: Vec<String>,
    /// `None` disables outgoing throttling.
    pub throttle: Option<ThrottleConfig>,
    /// Interval between lag-check PINGs once registered.
    pub ping_interval: Duration,
    /// Close the connection after this long without receiving anything.
    pub ping_timeout: Duration,
    /// Decoding fallback for parameters that are not valid UTF-8.
    pub fallback_encoding: &'static Encoding,
    /// Channels (with optional keys) joined after registration.
    pub autojoin: Vec<(String, Option<String>)>,
}

impl ConnectionConfig {
    pub fn new(nick: impl Into<String>) -> Self {
        let nick = nick.into();
        Self {
            alt_nicks: Vec::new(),
            username: nick.clone(),
            realname: nick.clone(),
            nick,
            password: None,
            wanted_caps: DEFAULT_CAPS.iter().map(|s| s.to_string()).collect(),
            throttle: Some(ThrottleConfig::default()),
            ping_interval: Duration::from_secs(30),
            ping_timeout: Duration::from_secs(120),
            fallback_encoding: encoding_rs::WINDOWS_1252,
            autojoin: Vec::new(),
        }
    }
}
