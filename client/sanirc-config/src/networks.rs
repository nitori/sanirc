//! `networks.toml`: the network list and the global identity.

use sanirc_client::{ConnectionConfig, NickServConfig, OperConfig, SaslConfig, SaslMechanism};
use serde::Deserialize;

use crate::secret_store::{SecretKind, Secrets};
use crate::settings::JoinPartMode;

pub const NETWORKS_VERSION: u32 = 1;

fn yes() -> bool {
    true
}

fn version() -> u32 {
    NETWORKS_VERSION
}

#[derive(Clone, Debug, Deserialize)]
pub struct NetworksFile {
    #[serde(default = "version")]
    pub version: u32,
    /// Global defaults for every network that does not override them.
    #[serde(default)]
    pub identity: Identity,
    #[serde(default, rename = "network")]
    pub networks: Vec<NetworkEntry>,
}

impl Default for NetworksFile {
    fn default() -> Self {
        Self {
            version: NETWORKS_VERSION,
            identity: Identity::default(),
            networks: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Identity {
    pub nick: Option<String>,
    pub alt_nicks: Option<Vec<String>>,
    pub username: Option<String>,
    pub realname: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Server {
    pub host: String,
    /// Defaults to 6697 with TLS, 6667 without.
    pub port: Option<u16>,
    #[serde(default = "yes")]
    pub tls: bool,
}

impl Server {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(if self.tls { 6697 } else { 6667 })
    }
}

/// `"#chan"` or `{ channel = "#chan", key = "…" }`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum AutoJoin {
    Channel(String),
    Keyed {
        channel: String,
        key: Option<String>,
    },
}

impl AutoJoin {
    pub fn channel(&self) -> &str {
        match self {
            AutoJoin::Channel(c) | AutoJoin::Keyed { channel: c, .. } => c,
        }
    }

    pub fn key(&self) -> Option<&str> {
        match self {
            AutoJoin::Channel(_) => None,
            AutoJoin::Keyed { key, .. } => key.as_deref(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Login {
    #[default]
    None,
    /// `PASS` before registration (bouncers, some networks).
    ServerPassword,
    SaslPlain,
    /// The network's client certificate (`client_cert`) identifies the
    /// account.
    SaslExternal,
    /// `IDENTIFY <account> <password>` to NickServ once registered.
    #[serde(rename = "nickserv")]
    NickServ,
}

impl Login {
    pub const ALL: [Login; 5] = [
        Login::None,
        Login::ServerPassword,
        Login::SaslPlain,
        Login::SaslExternal,
        Login::NickServ,
    ];

    /// As written in `networks.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Login::None => "none",
            Login::ServerPassword => "server-password",
            Login::SaslPlain => "sasl-plain",
            Login::SaslExternal => "sasl-external",
            Login::NickServ => "nickserv",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct NetworkEntry {
    pub name: String,
    /// Tried in order; a failed connection moves on to the next one.
    pub servers: Vec<Server>,
    #[serde(default)]
    pub autoconnect: bool,
    pub nick: Option<String>,
    pub alt_nicks: Option<Vec<String>>,
    pub username: Option<String>,
    pub realname: Option<String>,
    #[serde(default)]
    pub login: Login,
    /// Account name for SASL and NickServ logins; defaults to the nick. (The
    /// key and the password's `sasl_password` predate NickServ logins.)
    pub sasl_username: Option<String>,
    /// Disconnect instead of continuing unauthenticated when SASL fails.
    #[serde(default)]
    pub sasl_required: bool,
    /// The IRC operator login's name (`OPER <name> <password>`; the password
    /// is a secret).
    pub oper_name: Option<String>,
    /// The client certificate presented over TLS: an id from `certs.toml`.
    /// Needed by SASL EXTERNAL; with other logins, servers can still match it
    /// (CertFP).
    pub client_cert: Option<String>,
    #[serde(default)]
    pub autojoin: Vec<AutoJoin>,
    /// User modes to set once connected, e.g. `+iw` or `-x`.
    pub user_modes: Option<String>,
    /// Commands run once connected (after the MOTD, before the auto-join),
    /// as typed in the input line; `$nick` is the current nick.
    #[serde(default)]
    pub connect_commands: Vec<String>,
    /// Reconnect automatically after an unexpected disconnect.
    #[serde(default = "yes")]
    pub reconnect: bool,
    #[serde(default = "yes")]
    pub throttle: bool,
    /// Write chat logs, history and the raw log for this network (as far as
    /// the global `[log]` settings allow).
    #[serde(default = "yes")]
    pub log: bool,
    /// Reopen the channels and queries open at the last exit; `None` follows
    /// `buffers.restore_session` in `settings.toml`.
    pub restore_session: Option<bool>,
    /// How join, part, quit and nick change lines appear; `None` follows
    /// `display.joinpart` in `settings.toml`.
    pub joinpart: Option<JoinPartMode>,
    /// The name the network's logs and history are filed under, when it isn't
    /// `name`: set by sanirc when a rename couldn't move them (the new name had
    /// logs already), so they stay where they are.
    pub log_folder: Option<String>,
    /// Skip TLS certificate validation. Dangerous; for self-signed test servers.
    #[serde(default)]
    pub accept_invalid_cert: bool,
    /// Fallback for text that is not valid UTF-8 (default `windows-1252`).
    pub encoding: Option<String>,
}

impl NetworksFile {
    /// Find a network by name, ignoring case.
    pub fn find(&self, name: &str) -> Option<&NetworkEntry> {
        self.networks
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(name))
    }

    /// Problems that make individual entries unusable, for display.
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.version > NETWORKS_VERSION {
            problems.push(format!(
                "version {} is newer than this sanirc understands ({NETWORKS_VERSION})",
                self.version
            ));
        }
        for (i, n) in self.networks.iter().enumerate() {
            if n.name.trim().is_empty() {
                problems.push(format!("network #{} has no name", i + 1));
            }
            if self.networks[..i]
                .iter()
                .any(|m| m.name.eq_ignore_ascii_case(&n.name))
            {
                problems.push(format!("network name `{}` is used twice", n.name));
            }
            if n.servers.is_empty() {
                problems.push(format!("network `{}` has no servers", n.name));
            }
            if n.servers.iter().any(|s| s.host.trim().is_empty()) {
                problems.push(format!("network `{}` has a server without host", n.name));
            }
            if let Some(modes) = &n.user_modes
                && let Err(e) = valid_user_modes(modes)
            {
                problems.push(format!("network `{}`: user_modes `{modes}`: {e}", n.name));
            }
        }
        problems
    }

    /// Connection settings for an ad-hoc connection (`/server host`).
    pub fn adhoc_config(&self, fallback_nick: &str) -> ConnectionConfig {
        identity_config(&self.identity, &Identity::default(), fallback_nick)
    }
}

impl NetworkEntry {
    /// A new network with the same defaults as an entry in the file.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            servers: Vec::new(),
            autoconnect: false,
            nick: None,
            alt_nicks: None,
            username: None,
            realname: None,
            login: Login::None,
            sasl_username: None,
            sasl_required: false,
            oper_name: None,
            client_cert: None,
            autojoin: Vec::new(),
            user_modes: None,
            connect_commands: Vec::new(),
            reconnect: true,
            throttle: true,
            log: true,
            restore_session: None,
            joinpart: None,
            log_folder: None,
            accept_invalid_cert: false,
            encoding: None,
        }
    }

    fn identity(&self) -> Identity {
        Identity {
            nick: self.nick.clone(),
            alt_nicks: self.alt_nicks.clone(),
            username: self.username.clone(),
            realname: self.realname.clone(),
        }
    }

    /// Whether connecting should wait while the passwords are locked: the
    /// login method needs a password, there is an operator login, or a
    /// client certificate (generated ones are in the password store)
    /// (`docs/client/configuration/storage.md#unlocking`).
    pub fn needs_unlock(&self) -> bool {
        self.login != Login::None
            || self.oper_name.as_ref().is_some_and(|n| !n.is_empty())
            || self.client_cert.is_some()
    }

    /// Build the protocol configuration, pulling passwords from `secrets`.
    pub fn connection_config(
        &self,
        global: &Identity,
        secrets: &Secrets,
        fallback_nick: &str,
    ) -> Result<ConnectionConfig, String> {
        let mut cfg = identity_config(global, &self.identity(), fallback_nick);
        let read_error = |kind: SecretKind, e: String| {
            format!(
                "cannot read the {} of network `{}`: {e}",
                kind.label(),
                self.name
            )
        };
        // A password the login method needs: an error while locked.
        let lookup = |kind: SecretKind| {
            secrets
                .get(&self.name, kind)
                .map_err(|e| read_error(kind, e))
        };
        // One that may be missing (a server password beside another login, an
        // operator login): skipped while locked.
        let optional = |kind: SecretKind| {
            secrets
                .get_optional(&self.name, kind)
                .map_err(|e| read_error(kind, e))
        };
        let missing = |kind: SecretKind| {
            format!(
                "network `{}` has no {} stored (set it in Settings → Networks)",
                self.name,
                kind.label()
            )
        };
        let server_password = match self.login {
            Login::ServerPassword => lookup(SecretKind::ServerPassword)?,
            _ => optional(SecretKind::ServerPassword)?,
        };
        match self.login {
            Login::None => {}
            Login::ServerPassword => {
                let kind = SecretKind::ServerPassword;
                cfg.password = Some(server_password.clone().ok_or_else(|| missing(kind))?);
            }
            Login::SaslPlain => {
                let kind = SecretKind::SaslPassword;
                let password = lookup(kind)?.ok_or_else(|| missing(kind))?;
                cfg.sasl = Some(SaslConfig {
                    mechanism: SaslMechanism::Plain {
                        username: self
                            .sasl_username
                            .clone()
                            .unwrap_or_else(|| cfg.nick.clone()),
                        password,
                    },
                    required: self.sasl_required,
                });
            }
            Login::SaslExternal => {
                if self.client_cert.is_none() {
                    return Err(format!(
                        "network `{}` logs in with SASL EXTERNAL but has no client certificate \
                         (choose one in Settings → Networks)",
                        self.name
                    ));
                }
                cfg.sasl = Some(SaslConfig {
                    mechanism: SaslMechanism::External,
                    required: self.sasl_required,
                });
            }
            Login::NickServ => {
                let kind = SecretKind::SaslPassword;
                let password = lookup(kind)?.ok_or_else(|| missing(kind))?;
                // Always with the account, so it works on an alternative nick
                // too (someone may hold ours for a moment).
                cfg.nickserv = Some(NickServConfig {
                    account: Some(
                        self.sasl_username
                            .clone()
                            .unwrap_or_else(|| cfg.nick.clone()),
                    ),
                    password,
                });
            }
        }
        // An operator login is optional: without a password, there is none.
        if let Some(name) = self.oper_name.clone().filter(|n| !n.is_empty())
            && let Some(password) = optional(SecretKind::OperPassword)?
        {
            cfg.oper = Some(OperConfig { name, password });
        }
        // A server password can accompany any login method (e.g. a bouncer).
        if cfg.password.is_none() {
            cfg.password = server_password;
        }
        if !self.throttle {
            cfg.throttle = None;
        }
        if let Some(label) = &self.encoding {
            cfg.fallback_encoding = encoding_rs::Encoding::for_label(label.as_bytes())
                .ok_or_else(|| format!("network `{}`: unknown encoding `{label}`", self.name))?;
        }
        cfg.autojoin = self
            .autojoin
            .iter()
            .map(|a| (a.channel().into(), a.key().map(Into::into)))
            .collect();
        cfg.user_modes = self
            .user_modes
            .clone()
            .filter(|m| valid_user_modes(m).is_ok());
        // The application runs the connect commands, then releases the
        // auto-join.
        cfg.hold_autojoin = self.connect_commands.iter().any(|c| !c.trim().is_empty());
        Ok(cfg)
    }
}

/// User modes to set: groups of `+` or `-` and letters (`+iw`, `-x+w`).
pub fn valid_user_modes(modes: &str) -> Result<(), String> {
    let modes = modes.trim();
    let groups_ok = modes.starts_with(['+', '-'])
        && modes
            .split(['+', '-'])
            .skip(1)
            .all(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_alphabetic()));
    if modes.is_empty() || groups_ok {
        Ok(())
    } else {
        Err("Signs and letters, e.g. +iw or -x+w.".into())
    }
}

/// Per-network values win over global ones, which win over the fallback nick.
fn identity_config(global: &Identity, local: &Identity, fallback_nick: &str) -> ConnectionConfig {
    let nick = local
        .nick
        .clone()
        .or_else(|| global.nick.clone())
        .unwrap_or_else(|| fallback_nick.to_string());
    let mut cfg = ConnectionConfig::new(nick.clone());
    cfg.alt_nicks = local
        .alt_nicks
        .clone()
        .or_else(|| global.alt_nicks.clone())
        .unwrap_or_default();
    cfg.username = local
        .username
        .clone()
        .or_else(|| global.username.clone())
        .unwrap_or_else(|| nick.clone());
    cfg.realname = local
        .realname
        .clone()
        .or_else(|| global.realname.clone())
        .unwrap_or(nick);
    cfg
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::parse;
    use crate::secret_store::{MemoryStore, SecretStore};

    fn networks(text: &str) -> crate::Loaded<NetworksFile> {
        parse(text, Path::new("networks.toml")).unwrap()
    }

    const SAMPLE: &str = r##"
version = 1
[identity]
nick = "alice"
alt_nicks = ["alice_"]

[[network]]
name = "Example"
servers = [{ host = "irc.example.org" }, { host = "irc2.example.org", port = 6667, tls = false }]
autojoin = ["#one", { channel = "#two", key = "k" }]
login = "sasl-plain"
sasl_username = "alice-account"
nick = "alice2"
encoding = "latin1"
throttle = false
"##;

    #[test]
    fn parses_and_resolves() {
        let l = networks(SAMPLE);
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        let file = l.value;
        assert!(file.validate().is_empty());
        let net = file.find("example").unwrap();
        assert_eq!(net.servers[0].port(), 6697);
        assert_eq!(net.servers[1].port(), 6667);

        let store = MemoryStore::default();
        store
            .set("Example", SecretKind::SaslPassword, "pw")
            .unwrap();
        let cfg = net
            .connection_config(&file.identity, &Secrets::new(Some(&store)), "fallback")
            .unwrap();
        assert_eq!(cfg.nick, "alice2");
        assert_eq!(cfg.alt_nicks, vec!["alice_"]);
        assert_eq!(cfg.username, "alice2");
        assert!(cfg.throttle.is_none());
        assert_eq!(cfg.fallback_encoding, encoding_rs::WINDOWS_1252);
        assert_eq!(
            cfg.autojoin,
            vec![
                (b"#one".to_vec(), None),
                (b"#two".to_vec(), Some(b"k".to_vec()))
            ]
        );
        let sasl = cfg.sasl.unwrap();
        assert_eq!(
            sasl.mechanism,
            SaslMechanism::Plain {
                username: "alice-account".into(),
                password: "pw".into()
            }
        );
    }

    #[test]
    fn missing_secret_is_an_error() {
        let file = networks(SAMPLE).value;
        let store = MemoryStore::default();
        let err = file.networks[0]
            .connection_config(&file.identity, &Secrets::new(Some(&store)), "x")
            .unwrap_err();
        assert!(err.contains("no account password stored"), "{err}");

        store
            .set("example", SecretKind::SaslPassword, "from-store")
            .unwrap();
        let cfg = file.networks[0]
            .connection_config(&file.identity, &Secrets::new(Some(&store)), "x")
            .unwrap();
        assert!(matches!(
            cfg.sasl.unwrap().mechanism,
            SaslMechanism::Plain { password, .. } if password == "from-store"
        ));
    }

    #[test]
    fn sasl_external_needs_a_certificate() {
        let text = "[[network]]\nname = \"N\"\nservers = [{ host = \"h\" }]\n\
                    login = \"sasl-external\"\nsasl_required = true\n";
        let mut file = networks(text).value;
        let store = MemoryStore::default();
        let secrets = Secrets::new(Some(&store));
        let err = file.networks[0]
            .connection_config(&file.identity, &secrets, "x")
            .unwrap_err();
        assert!(err.contains("no client certificate"), "{err}");
        file.networks[0].client_cert = Some("0123456789abcdef".into());
        assert!(file.networks[0].needs_unlock());
        let sasl = file.networks[0]
            .connection_config(&file.identity, &secrets, "x")
            .unwrap()
            .sasl
            .unwrap();
        assert_eq!(sasl.mechanism, SaslMechanism::External);
        assert!(sasl.required);
    }

    #[test]
    fn locked_store() {
        let file = networks(SAMPLE).value;
        let sasl = &file.networks[0];
        assert!(sasl.needs_unlock());
        let err = sasl
            .connection_config(&file.identity, &Secrets::new(None), "x")
            .unwrap_err();
        assert!(err.contains("locked"), "{err}");

        // No login, no operator: connects without its optional server password.
        let plain = NetworkEntry::new("Plain");
        assert!(!plain.needs_unlock());
        let cfg = plain
            .connection_config(&file.identity, &Secrets::new(None), "x")
            .unwrap();
        assert!(cfg.password.is_none());

        let mut oper = NetworkEntry::new("Oper");
        oper.oper_name = Some("admin".into());
        assert!(oper.needs_unlock());
    }

    #[test]
    fn nickserv_login_knows_the_account() {
        let file = networks(
            "[[network]]\nname = \"A\"\nservers = [{ host = \"h\" }]\nnick = \"alice\"\n\
             login = \"nickserv\"\n",
        )
        .value;
        let store = MemoryStore::default();
        store.set("A", SecretKind::SaslPassword, "pw").unwrap();
        let secrets = Secrets::new(Some(&store));
        let cfg = file.networks[0]
            .connection_config(&file.identity, &secrets, "x")
            .unwrap();
        assert!(cfg.sasl.is_none());
        // No account set: the nick, so it can be named on an alternative nick.
        let ns = cfg.nickserv.unwrap();
        assert_eq!(ns.account.as_deref(), Some("alice"));
        assert_eq!(ns.identify(true), "IDENTIFY pw");
        assert_eq!(ns.identify(false), "IDENTIFY alice pw");

        let mut entry = file.networks[0].clone();
        entry.sasl_username = Some("acct".into());
        let cfg = entry
            .connection_config(&file.identity, &secrets, "x")
            .unwrap();
        assert_eq!(cfg.nickserv.unwrap().identify(false), "IDENTIFY acct pw");
    }

    #[test]
    fn unknown_keys_are_warnings() {
        let l = networks(
            "[identity]\nnikc = \"x\"\n[[network]]\nname = \"A\"\nservers = [{ host = \"h\", prot = 1 }]\n",
        );
        assert_eq!(l.warnings.len(), 2, "{:?}", l.warnings);
        assert!(l.warnings[0].contains("identity.nikc"));
        assert!(l.warnings[1].contains("prot"));
    }

    #[test]
    fn type_errors_have_a_location() {
        let err = parse::<NetworksFile>(
            "[[network]]\nname = \"A\"\nservers = \"nope\"\n",
            Path::new("networks.toml"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("line 3"), "{err}");
    }

    #[test]
    fn validation() {
        let file = networks(
            "[[network]]\nname = \"A\"\nservers = []\n[[network]]\nname = \"a\"\nservers = [{ host = \"h\" }]\n",
        )
        .value;
        let problems = file.validate();
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn adhoc_uses_global_identity() {
        let file = networks("[identity]\nnick = \"bob\"\nrealname = \"Bob\"\n").value;
        let cfg = file.adhoc_config("fallback");
        assert_eq!((cfg.nick.as_str(), cfg.realname.as_str()), ("bob", "Bob"));
        let cfg = NetworksFile::default().adhoc_config("fallback");
        assert_eq!(cfg.nick, "fallback");
    }
}
