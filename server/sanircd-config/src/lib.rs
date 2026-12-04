//! `sanircd.toml`: the server's configuration file.
//!
//! Every setting has a default, so an empty file (or none) is a working
//! configuration. Unknown keys are errors, with the line they are on: a typo
//! should stop the server, not be ignored. Relative paths (MOTD file, TLS
//! certificate, database) are relative to the config file's folder. See
//! `sanircd.example.toml` in the repository for every setting.

use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Where the server looks when `--config` isn't given: the working directory.
pub const DEFAULT_PATH: &str = "sanircd.toml";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: ServerSection,
    pub listen: ListenSection,
    /// The certificate for the TLS listeners. Without this section, TLS uses
    /// `sanircd-cert.pem` / `sanircd-key.pem` if they exist.
    pub tls: Option<TlsSection>,
    pub motd: Option<MotdSection>,
    pub limits: LimitsSection,
    pub connections: ConnectionsSection,
    pub cloak: CloakSection,
    pub admin: AdminSection,
    pub services: ServicesSection,
    pub log: LogSection,
    /// `[[oper]]` entries: who may become an operator.
    #[serde(rename = "oper")]
    pub opers: Vec<OperSection>,
}

/// One `[[oper]]` entry: `OPER <name> <password>` from a matching host.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OperSection {
    /// What `OPER` asks for; not a nick or an account.
    pub name: String,
    /// An argon2 hash (`$argon2id$…`), from `sanircd --hash-password`.
    pub password: String,
    /// `user@host` masks the operator may connect from. Required: `[]`
    /// makes the entry unusable, `["*@*"]` allows any host.
    pub hosts: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ServerSection {
    /// The server's name, the source of its messages.
    pub name: String,
    /// The network's name, shown to clients.
    pub network: String,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            name: "irc.localhost".into(),
            network: "Local".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ListenSection {
    /// Plaintext listeners.
    pub plain: Vec<SocketAddr>,
    /// TLS listeners. Not set: 127.0.0.1:6697, if the certificate is there.
    pub tls: Option<Vec<SocketAddr>>,
}

impl Default for ListenSection {
    fn default() -> Self {
        Self {
            plain: vec![SocketAddr::from(([127, 0, 0, 1], 6667))],
            tls: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TlsSection {
    /// PEM: the server's certificate, then any intermediates.
    pub cert: PathBuf,
    /// PEM: its private key.
    pub key: PathBuf,
}

/// The message of the day: from a file, or written out here. Exactly one.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MotdSection {
    pub file: Option<PathBuf>,
    pub text: Option<String>,
}

/// Overrides of the server's limits; unset ones keep their defaults.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct LimitsSection {
    pub nick_len: Option<usize>,
    pub user_len: Option<usize>,
    pub channel_len: Option<usize>,
    pub topic_len: Option<usize>,
    pub kick_len: Option<usize>,
    pub away_len: Option<usize>,
    pub realname_len: Option<usize>,
    pub channels_per_client: Option<usize>,
    pub max_list: Option<usize>,
    pub modes_per_command: Option<usize>,
    pub max_targets: Option<usize>,
    pub monitor: Option<usize>,
    pub whowas: Option<usize>,
    /// Seconds to complete registration.
    pub registration_timeout: Option<u64>,
    /// Seconds of silence before the server sends a PING.
    pub ping_interval: Option<u64>,
    /// Seconds to answer that PING.
    pub ping_timeout: Option<u64>,
}

/// What ADMIN shows; all optional.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AdminSection {
    pub location: Option<String>,
    pub organisation: Option<String>,
    pub email: Option<String>,
}

/// Connections per address (IPv6: per network prefix).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ConnectionsSection {
    /// Open at once from one address.
    pub per_ip: usize,
    /// New ones from one address per minute.
    pub per_ip_per_minute: usize,
    /// IPv6 addresses in the same network of this length count as one.
    pub ipv6_prefix: u8,
    /// Addresses and ranges that skip the limits and K-lines (IP, CIDR or
    /// IPv4 wildcards; checked when the server applies them).
    pub exempt: Vec<String>,
    /// Look up each client's host name (reverse DNS, confirmed forward).
    pub resolve_hosts: bool,
    /// Seconds registration waits for that lookup.
    pub resolve_timeout: u64,
    /// User modes every connection starts with: `i` (invisible) and `x`
    /// (cloaked host, needs a `[cloak] key`), e.g. `+ix`.
    pub user_modes: String,
}

impl ConnectionsSection {
    /// `user_modes` as (invisible, cloaked); `None` if it has other letters.
    pub fn modes(&self) -> Option<(bool, bool)> {
        let letters = self
            .user_modes
            .strip_prefix('+')
            .unwrap_or(&self.user_modes);
        let (mut invisible, mut cloaked) = (false, false);
        for letter in letters.chars() {
            match letter {
                'i' => invisible = true,
                'x' => cloaked = true,
                _ => return None,
            }
        }
        Some((invisible, cloaked))
    }
}

/// `[cloak]`: how hosts are cloaked (user mode `+x`).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct CloakSection {
    /// The secret the cloaks are made with (at least 30 characters). Without
    /// it there is no cloaking. Changing it changes every cloak.
    pub key: Option<String>,
    /// The last label of address cloaks.
    pub ip_suffix: String,
}

impl Default for CloakSection {
    fn default() -> Self {
        Self {
            key: None,
            ip_suffix: "ip".into(),
        }
    }
}

impl Default for ConnectionsSection {
    fn default() -> Self {
        Self {
            per_ip: 5,
            per_ip_per_minute: 10,
            ipv6_prefix: 64,
            exempt: vec!["127.0.0.1".into(), "::1".into()],
            resolve_hosts: true,
            resolve_timeout: 5,
            user_modes: "+ix".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ServicesSection {
    /// The services database (accounts, registered channels).
    pub db: PathBuf,
    /// Seconds someone may use a registered nick without logging in.
    pub guard_delay: u64,
    /// Failed logins per connection before it is closed.
    pub max_failed_logins: u32,
    pub min_password_len: usize,
    /// Client certificate fingerprints per account (NickServ CERT ADD); 0
    /// turns client certificates off (no CERT, no SASL EXTERNAL).
    pub max_certs: usize,
}

impl Default for ServicesSection {
    fn default() -> Self {
        Self {
            db: "sanircd.db".into(),
            guard_delay: 30,
            max_failed_logins: 5,
            min_password_len: 8,
            max_certs: 5,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct LogSection {
    /// `off`, `error`, `warn`, `info`, `debug`, `trace`, or per module
    /// (`warn,sanircd_net=debug`). `$SANIRCD_LOG` and `--log-level` win.
    pub level: Option<String>,
}

/// A config file that can't be used, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    /// The file, if it came from one.
    pub path: Option<PathBuf>,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {}", path.display(), self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Read and check `path`. Relative paths in it are made relative to its
    /// folder.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let error = |message: String| ConfigError {
            path: Some(path.to_path_buf()),
            message,
        };
        let text = std::fs::read_to_string(path).map_err(|e| error(e.to_string()))?;
        let mut config = Config::parse(&text).map_err(|e| error(e.message))?;
        if let Some(dir) = path.parent() {
            config.resolve_paths(dir);
        }
        Ok(config)
    }

    /// Parse and check a config's text (paths stay as written).
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let config: Config = toml::from_str(text).map_err(|e| ConfigError {
            path: None,
            message: e.to_string().trim_end().to_string(),
        })?;
        config.check().map_err(|message| ConfigError {
            path: None,
            message,
        })?;
        Ok(config)
    }

    fn check(&self) -> Result<(), String> {
        for (key, value) in [
            ("server.name", &self.server.name),
            ("server.network", &self.server.network),
        ] {
            if !is_token(value) {
                return Err(format!(
                    "{key} = {value:?}: use letters, digits, '.', '-' and '_' only"
                ));
            }
        }
        if let Some(motd) = &self.motd {
            match (&motd.file, &motd.text) {
                (Some(_), Some(_)) => return Err("[motd]: give file or text, not both".into()),
                (None, None) => return Err("[motd]: give file or text".into()),
                _ => {}
            }
        }
        let l = &self.limits;
        let positive = [
            ("limits.nick_len", l.nick_len),
            ("limits.user_len", l.user_len),
            ("limits.channel_len", l.channel_len),
            ("limits.topic_len", l.topic_len),
            ("limits.kick_len", l.kick_len),
            ("limits.away_len", l.away_len),
            ("limits.realname_len", l.realname_len),
            ("limits.channels_per_client", l.channels_per_client),
            ("limits.max_list", l.max_list),
            ("limits.modes_per_command", l.modes_per_command),
            ("limits.max_targets", l.max_targets),
            ("limits.monitor", l.monitor),
            ("limits.whowas", l.whowas),
        ];
        let seconds = [
            ("limits.registration_timeout", l.registration_timeout),
            ("limits.ping_interval", l.ping_interval),
            ("limits.ping_timeout", l.ping_timeout),
            ("services.guard_delay", Some(self.services.guard_delay)),
        ];
        for (key, value) in positive {
            if value == Some(0) {
                return Err(format!("{key} must be at least 1"));
            }
        }
        for (key, value) in seconds {
            if value == Some(0) {
                return Err(format!("{key} must be at least 1 second"));
            }
        }
        let conn = &self.connections;
        if conn.per_ip == 0 || conn.per_ip_per_minute == 0 {
            return Err("[connections] per_ip and per_ip_per_minute must be at least 1".into());
        }
        if !(1..=128).contains(&conn.ipv6_prefix) {
            return Err("[connections] ipv6_prefix must be 1 to 128".into());
        }
        if !(1..=30).contains(&conn.resolve_timeout) {
            return Err("[connections] resolve_timeout must be 1 to 30 seconds".into());
        }
        if conn.modes().is_none() {
            return Err(format!(
                "[connections] user_modes {:?}: only i (invisible) and x (cloaked host)",
                conn.user_modes
            ));
        }
        self.check_cloak()?;
        if self.services.max_failed_logins == 0 {
            return Err("services.max_failed_logins must be at least 1".into());
        }
        let mut names = std::collections::HashSet::new();
        for oper in &self.opers {
            let name = &oper.name;
            if !is_token(name) {
                return Err(format!(
                    "[[oper]] name = {name:?}: use letters, digits, '.', '-' and '_' only"
                ));
            }
            if !names.insert(name) {
                return Err(format!("[[oper]] {name:?} is there twice"));
            }
            if !oper.password.starts_with("$argon2") {
                return Err(format!(
                    "[[oper]] {name:?}: password must be an argon2 hash (make one with sanircd --hash-password)"
                ));
            }
            if let Some(mask) = oper.hosts.iter().find(|m| !m.contains('@')) {
                return Err(format!(
                    "[[oper]] {name:?}: host mask {mask:?} needs a user part, e.g. \"*@{mask}\""
                ));
            }
        }
        Ok(())
    }

    /// Why the server can't start with this config's cloaking: `x` in
    /// `user_modes` without a `[cloak] key`. (Not a parse error, so a config
    /// without a key can still be read and checked.)
    pub fn cloak_problem(&self) -> Option<String> {
        let cloaked = self.connections.modes().is_some_and(|(_, x)| x);
        (cloaked && self.cloak.key.is_none()).then(|| {
            "[connections] user_modes has x (cloaked hosts), which needs a [cloak] key: \
             make one with `sanircd --gen-cloak-key`, or remove the x"
                .to_string()
        })
    }

    /// `[cloak]`: a long enough key if there is one, a suffix that is one
    /// host label.
    fn check_cloak(&self) -> Result<(), String> {
        let c = &self.cloak;
        if c.key.as_ref().is_some_and(|k| k.chars().count() < 30) {
            return Err(
                "[cloak] key must be at least 30 characters (`sanircd --gen-cloak-key` makes one)"
                    .into(),
            );
        }
        let label = |s: &str| {
            !s.is_empty()
                && !s.starts_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        if !label(&c.ip_suffix) {
            return Err(format!(
                "[cloak] ip_suffix {:?}: letters, digits and hyphens",
                c.ip_suffix
            ));
        }
        Ok(())
    }

    /// Make relative paths relative to `dir` (the config file's folder).
    pub fn resolve_paths(&mut self, dir: &Path) {
        let resolve = |p: &mut PathBuf| {
            if p.is_relative() {
                *p = dir.join(&*p);
            }
        };
        if let Some(tls) = &mut self.tls {
            resolve(&mut tls.cert);
            resolve(&mut tls.key);
        }
        if let Some(file) = self.motd.as_mut().and_then(|m| m.file.as_mut()) {
            resolve(file);
        }
        resolve(&mut self.services.db);
    }

    /// The MOTD's lines: read from its file, or from the text. Empty without
    /// a `[motd]` section.
    pub fn motd_lines(&self) -> Result<Vec<String>, ConfigError> {
        let Some(motd) = &self.motd else {
            return Ok(Vec::new());
        };
        let text = match (&motd.file, &motd.text) {
            (Some(path), _) => std::fs::read_to_string(path).map_err(|e| ConfigError {
                path: Some(path.clone()),
                message: format!("can't read the MOTD: {e}"),
            })?,
            (None, Some(text)) => text.clone(),
            (None, None) => String::new(),
        };
        Ok(text.lines().map(String::from).collect())
    }
}

/// What may go into protocol lines as a name: letters, digits, `.`, `-`,
/// `_`.
pub fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_the_defaults() {
        let config = Config::parse("").unwrap();
        assert_eq!(config, Config::default());
        assert_eq!(config.server.name, "irc.localhost");
        assert_eq!(config.listen.plain, ["127.0.0.1:6667".parse().unwrap()]);
        assert_eq!(config.listen.tls, None);
        assert_eq!(config.services.guard_delay, 30);
        assert_eq!(config.connections.per_ip, 5);
        assert!(config.admin.email.is_none());
        assert_eq!(config.connections.exempt, ["127.0.0.1", "::1"]);
        assert!(config.motd_lines().unwrap().is_empty());
    }

    #[test]
    fn the_example_is_valid() {
        let text = include_str!("../../../sanircd.example.toml");
        let config = Config::parse(text).unwrap();
        assert_eq!(config.server.name, "irc.example.org");
        assert!(config.motd_lines().unwrap().len() > 1);
    }

    #[test]
    fn errors_say_where() {
        let err = Config::parse("[server]\nname = \"x\"\nnmae = \"y\"\n").unwrap_err();
        assert!(err.message.contains("nmae"), "{err}");
        assert!(err.message.contains("line 3"), "{err}");
        let err = Config::parse("[listen]\nplain = [\"nonsense\"]\n").unwrap_err();
        assert!(err.message.contains("line 2"), "{err}");
        let err = Config::parse("[server]\nname = \"irc example\"\n").unwrap_err();
        assert!(err.message.contains("server.name"), "{err}");
        let err = Config::parse("[motd]\nfile = \"a\"\ntext = \"b\"\n").unwrap_err();
        assert!(err.message.contains("not both"), "{err}");
        let err = Config::parse("[motd]\n").unwrap_err();
        assert!(err.message.contains("file or text"), "{err}");
        let err = Config::parse("[connections]\nipv6_prefix = 0\n").unwrap_err();
        assert!(err.message.contains("ipv6_prefix"), "{err}");
        let err = Config::parse("[limits]\nping_interval = 0\n").unwrap_err();
        assert!(err.message.contains("ping_interval"), "{err}");
        let err = Config::parse("[tls]\ncert = \"c.pem\"\n").unwrap_err();
        assert!(err.message.contains("key"), "{err}");
    }

    #[test]
    fn cloaking() {
        // The defaults want cloaked hosts, which need a key to start.
        let config = Config::parse("").unwrap();
        assert_eq!(config.connections.modes(), Some((true, true)));
        assert!(config.cloak_problem().unwrap().contains("--gen-cloak-key"));
        let config = Config::parse("[connections]\nuser_modes = \"+i\"\n").unwrap();
        assert_eq!(config.cloak_problem(), None);
        let key = "k".repeat(30);
        let config = Config::parse(&format!("[cloak]\nkey = \"{key}\"\n")).unwrap();
        assert_eq!(config.cloak_problem(), None);
        assert_eq!(config.cloak.ip_suffix, "ip");

        let bad = [
            "[connections]\nuser_modes = \"+iw\"\n",
            "[cloak]\nkey = \"short\"\n",
            "[cloak]\nip_suffix = \"i.p\"\n",
            "[cloak]\naccount = \"user/{account}\"\n",
        ];
        for text in bad {
            assert!(Config::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn opers() {
        let hash = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2hoYXNo";
        let entry = |name: &str, password: &str, hosts: &str| {
            format!("[[oper]]\nname = \"{name}\"\npassword = \"{password}\"\nhosts = {hosts}\n")
        };
        let config = Config::parse(&format!(
            "{}{}",
            entry("admin", hash, r#"["*@127.0.0.1"]"#),
            entry("off", hash, "[]")
        ))
        .unwrap();
        assert_eq!(config.opers.len(), 2);
        assert_eq!(config.opers[0].hosts, ["*@127.0.0.1"]);
        assert!(config.opers[1].hosts.is_empty());
        // hosts is required.
        let err =
            Config::parse(&format!("[[oper]]\nname = \"a\"\npassword = \"{hash}\"\n")).unwrap_err();
        assert!(err.message.contains("hosts"), "{err}");
        let err = Config::parse(&entry("admin", "secret", "[]")).unwrap_err();
        assert!(err.message.contains("argon2"), "{err}");
        let err = Config::parse(&entry("admin", hash, r#"["127.0.0.1"]"#)).unwrap_err();
        assert!(err.message.contains("*@127.0.0.1"), "{err}");
        let err = Config::parse(&entry("a b", hash, "[]")).unwrap_err();
        assert!(err.message.contains("name"), "{err}");
        let twice = format!("{}{}", entry("a", hash, "[]"), entry("a", hash, "[]"));
        assert!(Config::parse(&twice).unwrap_err().message.contains("twice"));
    }

    #[test]
    fn motd_from_text_and_file() {
        let config = Config::parse("[motd]\ntext = \"\"\"\nHello\nthere\n\"\"\"\n").unwrap();
        assert_eq!(config.motd_lines().unwrap(), ["Hello", "there"]);

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("motd.txt"), "Line one\nLine two\n").unwrap();
        let path = dir.path().join("sanircd.toml");
        std::fs::write(
            &path,
            "[motd]\nfile = \"motd.txt\"\n[tls]\ncert = \"c.pem\"\nkey = \"/abs/k.pem\"\n",
        )
        .unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(config.motd_lines().unwrap(), ["Line one", "Line two"]);
        // Relative paths are relative to the config file's folder.
        let tls = config.tls.unwrap();
        assert_eq!(tls.cert, dir.path().join("c.pem"));
        assert_eq!(tls.key, PathBuf::from("/abs/k.pem"));
        assert_eq!(config.services.db, dir.path().join("sanircd.db"));

        std::fs::write(&path, "[motd]\nfile = \"missing.txt\"\n").unwrap();
        let err = Config::load(&path).unwrap().motd_lines().unwrap_err();
        assert!(err.to_string().contains("missing.txt"), "{err}");
        let err = Config::load(&dir.path().join("nope.toml")).unwrap_err();
        assert!(err.to_string().contains("nope.toml"), "{err}");
    }
}
