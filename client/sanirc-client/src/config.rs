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
    "echo-message",
    "labeled-response",
    "setname",
    "invite-notify",
    "account-tag",
];

/// How the transport of a connection is secured. Decides which parts of a
/// server's STS policy apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    Plaintext,
    /// TLS with a verified certificate.
    Tls,
    /// TLS without certificate verification: encrypted, but not "secure" in the
    /// STS sense.
    TlsUnverified,
}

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

/// A SASL mechanism and its credentials.
#[derive(Clone, PartialEq, Eq)]
pub enum SaslMechanism {
    /// `PLAIN`: account name and password, sent base64-encoded (only over TLS, please).
    Plain { username: String, password: String },
    /// `EXTERNAL`: the TLS client certificate identifies the account.
    External,
}

impl SaslMechanism {
    pub fn name(&self) -> &'static str {
        match self {
            SaslMechanism::Plain { .. } => "PLAIN",
            SaslMechanism::External => "EXTERNAL",
        }
    }
}

impl std::fmt::Debug for SaslMechanism {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaslMechanism::Plain { username, .. } => f
                .debug_struct("Plain")
                .field("username", username)
                .field("password", &"****")
                .finish(),
            SaslMechanism::External => f.write_str("External"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SaslConfig {
    pub mechanism: SaslMechanism,
    /// Disconnect if authentication fails instead of continuing unauthenticated.
    pub required: bool,
}

/// An IRC operator login (`OPER <name> <password>`), sent when asked.
#[derive(Clone, PartialEq, Eq)]
pub struct OperConfig {
    pub name: String,
    pub password: String,
}

// Never print the password.
impl std::fmt::Debug for OperConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperConfig")
            .field("name", &self.name)
            .field("password", &"****")
            .finish()
    }
}

/// `PRIVMSG NickServ :IDENTIFY [account] <password>`.
#[derive(Clone)]
pub struct NickServConfig {
    /// Optional: without it, NickServ identifies the nick in use.
    pub account: Option<String>,
    pub password: String,
}

impl NickServConfig {
    /// The text of the IDENTIFY message. On the account's own nick it's the
    /// plain `IDENTIFY <password>`: some services (euIRC) accept the form with
    /// the account there but still enforce the nick a minute later. On another
    /// nick (ours was taken) the account is named, so the login works anyway.
    pub fn identify(&self, on_account_nick: bool) -> String {
        match &self.account {
            Some(account) if !on_account_nick => {
                format!("IDENTIFY {account} {}", self.password)
            }
            _ => format!("IDENTIFY {}", self.password),
        }
    }
}

// Never print the password, not even in debug output.
impl std::fmt::Debug for NickServConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NickServConfig")
            .field("account", &self.account)
            .field("password", &"****")
            .finish()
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
    /// Authenticate with SASL during registration.
    pub sasl: Option<SaslConfig>,
    /// Identify to NickServ once registered, before joining channels; for
    /// networks without SASL.
    pub nickserv: Option<NickServConfig>,
    /// The notify list for this network: nicks watched with MONITOR, or
    /// polled with ISON.
    pub notify: Vec<String>,
    /// The IRC operator login, sent with [`ClientCommand::Oper`](crate::ClientCommand::Oper).
    pub oper: Option<OperConfig>,
    pub wanted_caps: Vec<String>,
    /// `None` disables outgoing throttling.
    pub throttle: Option<ThrottleConfig>,
    /// Interval between lag-check PINGs once registered.
    pub ping_interval: Duration,
    /// Close the connection after this long without receiving anything.
    pub ping_timeout: Duration,
    /// Decoding fallback for parameters that are not valid UTF-8.
    pub fallback_encoding: &'static Encoding,
    /// Channels (with optional keys) joined after registration. Bytes, so names
    /// learned from the server in a legacy encoding round-trip exactly.
    pub autojoin: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    /// Hold the auto-join after registration until
    /// [`ClientCommand::Autojoin`](crate::ClientCommand::Autojoin), so the
    /// application's connect commands go first.
    pub hold_autojoin: bool,
    /// User modes to set once registered, e.g. `+iw` or `-x` (sent as they
    /// are, before the auto-join).
    pub user_modes: Option<String>,
    /// How CTCP requests are answered.
    pub ctcp: crate::CtcpConfig,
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
            sasl: None,
            nickserv: None,
            oper: None,
            ctcp: crate::CtcpConfig::default(),
            notify: Vec::new(),
            wanted_caps: DEFAULT_CAPS.iter().map(|s| s.to_string()).collect(),
            throttle: Some(ThrottleConfig::default()),
            ping_interval: Duration::from_secs(30),
            ping_timeout: Duration::from_secs(120),
            fallback_encoding: encoding_rs::WINDOWS_1252,
            autojoin: Vec::new(),
            hold_autojoin: false,
            user_modes: None,
        }
    }
}
