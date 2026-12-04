//! The settings forms backed by `networks.toml`: their contracts, built-in
//! layouts, and the translation between drafts and config entries
//! (`docs/client/configuration/forms.md`).

use sanirc_forms::{
    Condition, Constraint, Contract, Draft, EnumOption, FieldDef, Finding, Form, Record,
    SecretEdit, Value,
};

use crate::certs::CertsFile;
use crate::networks::{AutoJoin, Identity, Login, NetworkEntry, Server};
use crate::secret_store::{SecretKind, SecretStore, Secrets};
use crate::settings::{
    BanType, BufferSettings, CHAT_KEEP_DAYS, CHAT_MAX_SIZE, CTCP_FLOOD_COUNT, CTCP_FLOOD_SECONDS,
    CtcpSettings, DisplaySettings, FloodSettings, InputSettings, IntRange, JoinPartMode,
    LogSettings, NoticeTarget, RAW_KEEP_DAYS, RAW_MAX_SIZE, REPLAY_LINES, ReplyTarget,
    SCROLLBACK_LINES, ServerNoticeTarget, SettingsFile, StoreKind, VersionReply,
};

pub const NETWORK_FORM: &str = "network.edit";
pub const IDENTITY_FORM: &str = "identity.edit";
pub const MESSAGES_FORM: &str = "messages.edit";
pub const LOGGING_FORM: &str = "logging.edit";
pub const PRIVACY_FORM: &str = "privacy.edit";
pub const PASSWORDS_FORM: &str = "passwords.edit";

const NETWORK_LAYOUT: &str = include_str!("../forms/network.edit.toml");
const IDENTITY_LAYOUT: &str = include_str!("../forms/identity.edit.toml");
const MESSAGES_LAYOUT: &str = include_str!("../forms/messages.edit.toml");
const LOGGING_LAYOUT: &str = include_str!("../forms/logging.edit.toml");
const PRIVACY_LAYOUT: &str = include_str!("../forms/privacy.edit.toml");
const PASSWORDS_LAYOUT: &str = include_str!("../forms/passwords.edit.toml");

fn no_spaces(v: &Value) -> Result<(), String> {
    if v.as_str().trim().contains(char::is_whitespace) {
        return Err("No spaces, please.".into());
    }
    Ok(())
}

fn channel_name(v: &Value) -> Result<(), String> {
    if v.as_str()
        .trim()
        .contains(|c: char| c.is_whitespace() || c == ',')
    {
        return Err("No spaces or commas.".into());
    }
    Ok(())
}

fn user_modes(v: &Value) -> Result<(), String> {
    crate::networks::valid_user_modes(v.as_str())
}

fn encoding_label(v: &Value) -> Result<(), String> {
    let label = v.as_str().trim();
    if !label.is_empty() && encoding_rs::Encoding::for_label(label.as_bytes()).is_none() {
        return Err("Unknown encoding (e.g. utf-8, windows-1252, iso-8859-15).".into());
    }
    Ok(())
}

/// The network editor's fields. `certs`: the client certificates to choose
/// from.
pub fn network_contract(certs: &CertsFile) -> Contract {
    use Constraint::{Custom, MaxLen, NonEmpty, NonEmptyWhen};
    let login_is = |name: &str| NonEmptyWhen(Condition::equals("login", name));
    let logins: Vec<(&'static str, &'static str)> = Login::ALL
        .iter()
        .map(|&l| {
            let label = match l {
                Login::None => "None",
                Login::ServerPassword => "Server password (PASS)",
                Login::SaslPlain => "SASL PLAIN (account and password)",
                Login::SaslExternal => "SASL EXTERNAL (client certificate)",
                Login::NickServ => "NickServ (IDENTIFY after connecting)",
            };
            (l.name(), label)
        })
        .collect();
    let cert_choices: Vec<EnumOption> = std::iter::once(EnumOption::new("", "None"))
        .chain(
            certs
                .cert
                .iter()
                .map(|c| EnumOption::new(c.id.clone(), c.name.clone())),
        )
        .collect();
    Contract::new(
        NETWORK_FORM,
        vec![
            FieldDef::string("name")
                .describe("Unique name of the network.")
                .constraint(NonEmpty)
                .constraint(MaxLen(64)),
            FieldDef::records(
                "servers",
                vec![
                    FieldDef::string("host")
                        .constraint(NonEmpty)
                        .constraint(Custom(no_spaces)),
                    FieldDef::int("port", Some(1), Some(65535))
                        .describe("Empty: 6697 with TLS, 6667 without."),
                    FieldDef::bool("tls", true),
                ],
            )
            .describe("Tried in order.")
            .constraint(NonEmpty),
            FieldDef::bool("autoconnect", false),
            FieldDef::string("nick").constraint(Custom(no_spaces)),
            FieldDef::string_list("alt_nicks"),
            FieldDef::string("username").constraint(Custom(no_spaces)),
            FieldDef::string("realname"),
            FieldDef::enumeration("login", &logins),
            FieldDef::string("sasl_username").constraint(Custom(no_spaces)),
            FieldDef::string("oper_name").constraint(Custom(no_spaces)),
            FieldDef::secret("oper_password"),
            // The account password, for SASL and NickServ logins.
            FieldDef::secret("sasl_password").constraint(NonEmptyWhen(Condition::In {
                field: "login".into(),
                values: vec!["sasl-plain".into(), "nickserv".into()],
            })),
            FieldDef::bool("sasl_required", false),
            FieldDef::choice("client_cert", cert_choices)
                .describe("Presented over TLS; SASL EXTERNAL logs in with it.")
                .constraint(login_is("sasl-external")),
            FieldDef::secret("server_password").constraint(login_is("server-password")),
            FieldDef::records(
                "autojoin",
                vec![
                    FieldDef::string("channel")
                        .constraint(NonEmpty)
                        .constraint(Custom(channel_name)),
                    FieldDef::string("key").constraint(Custom(no_spaces)),
                ],
            ),
            FieldDef::string("user_modes").constraint(Custom(user_modes)),
            FieldDef::records(
                "connect_commands",
                vec![FieldDef::string("command").constraint(NonEmpty)],
            ),
            FieldDef::bool("reconnect", true),
            FieldDef::bool("throttle", true),
            FieldDef::bool("log", true),
            FieldDef::enumeration(
                "restore_session",
                &[
                    ("inherit", "As set under Logging"),
                    ("on", "Reopen them"),
                    ("off", "Don't reopen them"),
                ],
            ),
            FieldDef::enumeration("joinpart", &JOINPART_CHOICES),
            FieldDef::bool("accept_invalid_cert", false),
            FieldDef::string("encoding").constraint(Custom(encoding_label)),
        ],
    )
}

pub fn identity_contract() -> Contract {
    Contract::new(
        IDENTITY_FORM,
        vec![
            FieldDef::string("nick").constraint(Constraint::Custom(no_spaces)),
            FieldDef::string_list("alt_nicks"),
            FieldDef::string("username").constraint(Constraint::Custom(no_spaces)),
            FieldDef::string("realname"),
        ],
    )
}

/// Where lines go (`[display]` in `settings.toml`).
pub fn messages_contract() -> Contract {
    let notice: Vec<(&'static str, &'static str)> = NoticeTarget::ALL
        .iter()
        .map(|&t| {
            let label = match t {
                NoticeTarget::Smart => {
                    "Smart: their query if open, else a channel you share, else the current buffer"
                }
                NoticeTarget::Current => "The current buffer",
                NoticeTarget::Server => "The server buffer",
            };
            (t.name(), label)
        })
        .collect();
    let reply: Vec<(&'static str, &'static str)> = ReplyTarget::ALL
        .iter()
        .map(|&t| {
            let label = match t {
                ReplyTarget::Current => "The buffer you typed the command in",
                ReplyTarget::Server => "The server buffer",
            };
            (t.name(), label)
        })
        .collect();
    let server: Vec<(&'static str, &'static str)> = ServerNoticeTarget::ALL
        .iter()
        .map(|&t| {
            let label = match t {
                ServerNoticeTarget::Server => "The server buffer",
                ServerNoticeTarget::Dedicated => "A \"Server notices\" buffer of their own",
            };
            (t.name(), label)
        })
        .collect();
    let ban: Vec<(&'static str, &'static str)> = BanType::ALL
        .iter()
        .map(|&t| {
            let label = match t {
                BanType::Host => "Host: *!*@host",
                BanType::Domain => "Domain: *!*@*.example.com (an address's /24)",
                BanType::UserHost => "User and host: *!*user@host",
                BanType::UserDomain => "User and domain: *!*user@*.example.com",
                BanType::Nick => "Nick: nick!*@*",
            };
            (t.name(), label)
        })
        .collect();
    Contract::new(
        MESSAGES_FORM,
        // display.notice_target, display.reply_target,
        // display.server_notice_target. (A description would be shown as help
        // where the layout has none.)
        vec![
            FieldDef::enumeration("notice_target", &notice),
            FieldDef::enumeration("reply_target", &reply),
            FieldDef::enumeration("server_notice_target", &server),
            FieldDef::bool("show_typing", true),
            FieldDef::bool("send_typing", true),
            FieldDef::enumeration("ban_type", &ban),
            // display.joinpart.
            FieldDef::enumeration("joinpart", &JOINPART_CHOICES[1..])
                .default_value(Value::str(JoinPartMode::default().name())),
        ],
    )
}

/// The choices for `joinpart`: the network editor's field has all of them,
/// the global one (Messages) all but the first.
const JOINPART_CHOICES: [(&str, &str); 4] = [
    ("inherit", "As set under Messages"),
    ("show", "Show every line"),
    ("collapse", "Collapse runs of them into one line"),
    ("hide", "Hide them"),
];

/// The network editor with its built-in layout, offering `certs`.
pub fn network_form(certs: &CertsFile) -> Result<Form, Vec<Finding>> {
    Form::load(network_contract(certs), NETWORK_LAYOUT)
}

/// The global identity form with its built-in layout.
pub fn identity_form() -> Result<Form, Vec<Finding>> {
    Form::load(identity_contract(), IDENTITY_LAYOUT)
}

/// The message routing form with its built-in layout.
pub fn messages_form() -> Result<Form, Vec<Finding>> {
    Form::load(messages_contract(), MESSAGES_LAYOUT)
}

pub fn messages_values(s: &SettingsFile) -> Vec<(String, Value)> {
    let d = &s.display;
    vec![
        ("show_typing".into(), Value::Bool(d.show_typing)),
        ("send_typing".into(), Value::Bool(s.input.send_typing)),
        ("ban_type".into(), Value::str(s.input.ban_type.name())),
        ("joinpart".into(), Value::str(d.joinpart.name())),
        ("notice_target".into(), Value::str(d.notice_target.name())),
        ("reply_target".into(), Value::str(d.reply_target.name())),
        (
            "server_notice_target".into(),
            Value::str(d.server_notice_target.name()),
        ),
    ]
}

/// The display and input settings a draft of the messages form describes;
/// `base` supplies everything the form doesn't show.
pub fn messages_entry(draft: &Draft, base: &SettingsFile) -> (DisplaySettings, InputSettings) {
    let input = InputSettings {
        send_typing: draft.get("send_typing").as_bool(),
        ban_type: BanType::from_name(draft.get("ban_type").as_str()).unwrap_or(base.input.ban_type),
    };
    let base = &base.display;
    let display = DisplaySettings {
        show_typing: draft.get("show_typing").as_bool(),
        notice_target: NoticeTarget::from_name(draft.get("notice_target").as_str())
            .unwrap_or(base.notice_target),
        reply_target: ReplyTarget::from_name(draft.get("reply_target").as_str())
            .unwrap_or(base.reply_target),
        server_notice_target: ServerNoticeTarget::from_name(
            draft.get("server_notice_target").as_str(),
        )
        .unwrap_or(base.server_notice_target),
        joinpart: JoinPartMode::from_name(draft.get("joinpart").as_str()).unwrap_or(base.joinpart),
        ..*base
    };
    (display, input)
}

/// Chat logs, history and the raw log (`[log]` plus the scrollback keys of
/// `[display]` in `settings.toml`).
/// An integer field for a setting, named after the last part of its key.
fn int_field(r: IntRange) -> FieldDef {
    FieldDef::int(
        r.key.rsplit('.').next().unwrap_or(r.key),
        Some(r.min.into()),
        Some(r.max.into()),
    )
    .constraint(Constraint::NonEmpty)
}

/// What others may learn or make us do: `[ctcp]` and `[flood]`.
pub fn privacy_contract() -> Contract {
    let version: Vec<(&'static str, &'static str)> = VersionReply::ALL
        .iter()
        .map(|&v| {
            let label = match v {
                VersionReply::Full => "Name, version and system, e.g. \"sanirc 0.1 (Windows)\"",
                VersionReply::Minimal => "Only the name: \"sanirc\"",
                VersionReply::NoReply => "Don't answer",
            };
            (v.name(), label)
        })
        .collect();
    Contract::new(
        PRIVACY_FORM,
        vec![
            FieldDef::enumeration("version_reply", &version),
            FieldDef::bool("time_reply", false),
            int_field(CTCP_FLOOD_COUNT),
            int_field(CTCP_FLOOD_SECONDS),
        ],
    )
}

/// The passwords form: which store passwords are kept in (`[secrets] store`).
/// Saving another choice moves them; the app does that, not this form.
pub fn passwords_contract() -> Contract {
    let stores: Vec<(&'static str, &'static str)> = StoreKind::ALL
        .iter()
        .map(|&k| {
            let label = match k {
                StoreKind::Keyring => {
                    "The system's keyring (Credential Manager, Keychain, Secret Service)"
                }
                StoreKind::Encrypted => "An encrypted file, unlocked with a master password",
                StoreKind::Plain => "A plain text file, secrets.toml (not recommended)",
            };
            (k.name(), label)
        })
        .collect();
    Contract::new(
        PASSWORDS_FORM,
        vec![FieldDef::enumeration("store", &stores)],
    )
}

/// The passwords form with its built-in layout.
pub fn passwords_form() -> Result<Form, Vec<Finding>> {
    Form::load(passwords_contract(), PASSWORDS_LAYOUT)
}

/// The store in use, as the form's value.
pub fn passwords_values(store: StoreKind) -> Vec<(String, Value)> {
    vec![("store".into(), Value::str(store.name()))]
}

/// The store chosen in the form.
pub fn passwords_entry(draft: &Draft) -> Option<StoreKind> {
    StoreKind::from_name(draft.get("store").as_str())
}

/// The privacy form with its built-in layout.
pub fn privacy_form() -> Result<Form, Vec<Finding>> {
    Form::load(privacy_contract(), PRIVACY_LAYOUT)
}

pub fn privacy_values(s: &SettingsFile) -> Vec<(String, Value)> {
    let int = |v: u32| Value::Int(v.into());
    [
        ("version_reply", Value::str(s.ctcp.version_reply.name())),
        ("time_reply", Value::Bool(s.ctcp.time_reply)),
        ("ctcp_count", int(s.flood.ctcp_count)),
        ("ctcp_seconds", int(s.flood.ctcp_seconds)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// The settings a draft of the privacy form describes.
pub fn privacy_entry(draft: &Draft, base: &SettingsFile) -> (CtcpSettings, FloodSettings) {
    let int = |field: &str, base: u32| {
        draft
            .get(field)
            .as_int()
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(base)
    };
    let ctcp = CtcpSettings {
        version_reply: VersionReply::from_name(draft.get("version_reply").as_str())
            .unwrap_or(base.ctcp.version_reply),
        time_reply: draft.get("time_reply").as_bool(),
    };
    let flood = FloodSettings {
        ctcp_count: int("ctcp_count", base.flood.ctcp_count),
        ctcp_seconds: int("ctcp_seconds", base.flood.ctcp_seconds),
    };
    (ctcp, flood)
}

pub fn logging_contract() -> Contract {
    let int = int_field;
    Contract::new(
        LOGGING_FORM,
        // Fields named after their settings keys (`log.*`, the `display.*`
        // scrollback keys, `buffers.restore_session`); no descriptions, since
        // those would be shown as help where the layout has none.
        vec![
            FieldDef::bool("enabled", true),
            FieldDef::bool("queries", true),
            int(REPLAY_LINES),
            int(SCROLLBACK_LINES),
            int(CHAT_MAX_SIZE),
            int(CHAT_KEEP_DAYS),
            FieldDef::bool("raw", true),
            int(RAW_MAX_SIZE),
            int(RAW_KEEP_DAYS),
            FieldDef::bool("restore_session", false),
        ],
    )
}

/// The logging form with its built-in layout.
pub fn logging_form() -> Result<Form, Vec<Finding>> {
    Form::load(logging_contract(), LOGGING_LAYOUT)
}

pub fn logging_values(s: &SettingsFile) -> Vec<(String, Value)> {
    let (d, l) = (&s.display, &s.log);
    let int = |v: u32| Value::Int(v.into());
    [
        ("restore_session", Value::Bool(s.buffers.restore_session)),
        ("enabled", Value::Bool(l.enabled)),
        ("queries", Value::Bool(l.queries)),
        ("replay_lines", int(d.replay_lines)),
        ("scrollback_lines", int(d.scrollback_lines)),
        ("chat_max_size", int(l.chat_max_size)),
        ("chat_keep_days", int(l.chat_keep_days)),
        ("raw", Value::Bool(l.raw)),
        ("raw_max_size", int(l.raw_max_size)),
        ("raw_keep_days", int(l.raw_keep_days)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// The settings a (valid) draft of the logging form describes; `base`
/// supplies everything the form doesn't show.
pub fn logging_entry(draft: &Draft, base: &SettingsFile) -> SettingsFile {
    let int = |field: &str, base: u32| {
        draft
            .get(field)
            .as_int()
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(base)
    };
    let (display, log) = (&base.display, &base.log);
    SettingsFile {
        display: DisplaySettings {
            replay_lines: int("replay_lines", display.replay_lines),
            scrollback_lines: int("scrollback_lines", display.scrollback_lines),
            ..*display
        },
        buffers: BufferSettings {
            restore_session: draft.get("restore_session").as_bool(),
        },
        log: LogSettings {
            enabled: draft.get("enabled").as_bool(),
            queries: draft.get("queries").as_bool(),
            chat_max_size: int("chat_max_size", log.chat_max_size),
            chat_keep_days: int("chat_keep_days", log.chat_keep_days),
            raw: draft.get("raw").as_bool(),
            raw_max_size: int("raw_max_size", log.raw_max_size),
            raw_keep_days: int("raw_keep_days", log.raw_keep_days),
        },
        ..base.clone()
    }
}

// ---------------------------------------------------------------- values

fn opt_str(v: &Option<String>) -> Value {
    Value::str(v.clone().unwrap_or_default())
}

fn opt_list(v: &Option<Vec<String>>) -> Value {
    Value::List(v.clone().unwrap_or_default())
}

/// Trimmed text, `None` when empty.
fn text(draft: &Draft, field: &str) -> Option<String> {
    let s = draft.get(field).as_str().trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn list(draft: &Draft, field: &str) -> Option<Vec<String>> {
    let items: Vec<String> = draft
        .get(field)
        .as_list()
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    (!items.is_empty()).then_some(items)
}

fn record(pairs: impl IntoIterator<Item = (&'static str, Value)>) -> Record {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn cell_text(r: &Record, key: &str) -> String {
    r.get(key)
        .map(|v| v.as_str().trim().to_string())
        .unwrap_or_default()
}

/// The values of the network editor for `entry`. Passwords are not loaded,
/// only whether they exist.
pub fn network_values(entry: &NetworkEntry, secrets: &Secrets) -> Vec<(String, Value)> {
    let stored = |kind| {
        Value::Secret(SecretEdit::Unchanged {
            stored: secrets.exists(&entry.name, kind),
        })
    };
    let servers = entry
        .servers
        .iter()
        .map(|s| {
            record([
                ("host", Value::str(&s.host)),
                (
                    "port",
                    s.port.map_or(Value::Empty, |p| Value::Int(p.into())),
                ),
                ("tls", Value::Bool(s.tls)),
            ])
        })
        .collect();
    let autojoin = entry
        .autojoin
        .iter()
        .map(|a| {
            record([
                ("channel", Value::str(a.channel())),
                ("key", Value::str(a.key().unwrap_or_default())),
            ])
        })
        .collect();
    [
        ("name", Value::str(&entry.name)),
        ("servers", Value::Records(servers)),
        ("autoconnect", Value::Bool(entry.autoconnect)),
        ("nick", opt_str(&entry.nick)),
        ("alt_nicks", opt_list(&entry.alt_nicks)),
        ("username", opt_str(&entry.username)),
        ("realname", opt_str(&entry.realname)),
        ("login", Value::str(entry.login.name())),
        ("sasl_username", opt_str(&entry.sasl_username)),
        ("sasl_password", stored(SecretKind::SaslPassword)),
        ("sasl_required", Value::Bool(entry.sasl_required)),
        ("client_cert", opt_str(&entry.client_cert)),
        ("oper_name", opt_str(&entry.oper_name)),
        ("oper_password", stored(SecretKind::OperPassword)),
        ("server_password", stored(SecretKind::ServerPassword)),
        ("autojoin", Value::Records(autojoin)),
        ("user_modes", opt_str(&entry.user_modes)),
        (
            "connect_commands",
            Value::Records(
                entry
                    .connect_commands
                    .iter()
                    .map(|c| record([("command", Value::str(c))]))
                    .collect(),
            ),
        ),
        ("reconnect", Value::Bool(entry.reconnect)),
        ("throttle", Value::Bool(entry.throttle)),
        ("log", Value::Bool(entry.log)),
        (
            "restore_session",
            Value::str(match entry.restore_session {
                None => "inherit",
                Some(true) => "on",
                Some(false) => "off",
            }),
        ),
        (
            "joinpart",
            Value::str(entry.joinpart.map_or("inherit", JoinPartMode::name)),
        ),
        (
            "accept_invalid_cert",
            Value::Bool(entry.accept_invalid_cert),
        ),
        ("encoding", opt_str(&entry.encoding)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// The network entry a (valid) draft describes.
pub fn network_entry(draft: &Draft) -> NetworkEntry {
    let servers = draft
        .get("servers")
        .as_records()
        .iter()
        .map(|r| Server {
            host: cell_text(r, "host"),
            port: r
                .get("port")
                .and_then(Value::as_int)
                .and_then(|p| u16::try_from(p).ok()),
            tls: r.get("tls").is_none_or(Value::as_bool),
        })
        .collect();
    let autojoin = draft
        .get("autojoin")
        .as_records()
        .iter()
        .map(|r| {
            let channel = cell_text(r, "channel");
            match cell_text(r, "key") {
                key if key.is_empty() => AutoJoin::Channel(channel),
                key => AutoJoin::Keyed {
                    channel,
                    key: Some(key),
                },
            }
        })
        .collect();
    NetworkEntry {
        name: text(draft, "name").unwrap_or_default(),
        servers,
        autoconnect: draft.get("autoconnect").as_bool(),
        nick: text(draft, "nick"),
        alt_nicks: list(draft, "alt_nicks"),
        username: text(draft, "username"),
        realname: text(draft, "realname"),
        login: Login::from_name(draft.get("login").as_str()).unwrap_or_default(),
        sasl_username: text(draft, "sasl_username"),
        sasl_required: draft.get("sasl_required").as_bool(),
        client_cert: text(draft, "client_cert"),
        oper_name: text(draft, "oper_name"),
        autojoin,
        user_modes: text(draft, "user_modes"),
        connect_commands: draft
            .get("connect_commands")
            .as_records()
            .iter()
            .map(|r| cell_text(r, "command"))
            .filter(|c| !c.is_empty())
            .collect(),
        reconnect: draft.get("reconnect").as_bool(),
        throttle: draft.get("throttle").as_bool(),
        log: draft.get("log").as_bool(),
        restore_session: match draft.get("restore_session").as_str() {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        },
        joinpart: JoinPartMode::from_name(draft.get("joinpart").as_str()),
        // Managed by sanirc, not in the form; the caller keeps the stored one.
        log_folder: None,
        accept_invalid_cert: draft.get("accept_invalid_cert").as_bool(),
        encoding: text(draft, "encoding"),
    }
}

/// What the draft wants done with each password.
pub fn secret_edits(draft: &Draft) -> Vec<(SecretKind, SecretEdit)> {
    [
        ("sasl_password", SecretKind::SaslPassword),
        ("server_password", SecretKind::ServerPassword),
        ("oper_password", SecretKind::OperPassword),
    ]
    .into_iter()
    .filter_map(|(field, kind)| draft.get(field).as_secret().map(|e| (kind, e.clone())))
    .collect()
}

/// A problem with the network name that the contract can't know about.
pub fn check_network_name<'a>(
    name: &str,
    mut others: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let name = name.trim();
    others
        .any(|o| o.eq_ignore_ascii_case(name))
        .then(|| format!("There is already a network called {name}."))
}

pub fn identity_values(id: &Identity) -> Vec<(String, Value)> {
    [
        ("nick", opt_str(&id.nick)),
        ("alt_nicks", opt_list(&id.alt_nicks)),
        ("username", opt_str(&id.username)),
        ("realname", opt_str(&id.realname)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

pub fn identity_entry(draft: &Draft) -> Identity {
    Identity {
        nick: text(draft, "nick"),
        alt_nicks: list(draft, "alt_nicks"),
        username: text(draft, "username"),
        realname: text(draft, "realname"),
    }
}

// --------------------------------------------------------------- secrets

/// Writes a network's passwords to the active password store.
pub struct SecretWriter<'a> {
    pub store: &'a dyn SecretStore,
}

impl SecretWriter<'_> {
    /// Whether these edits write or delete anything (a locked store must be
    /// unlocked first).
    pub fn touches_store(
        old_name: Option<&str>,
        name: &str,
        edits: &[(SecretKind, SecretEdit)],
    ) -> bool {
        let renamed = old_name.is_some_and(|old| !old.eq_ignore_ascii_case(name));
        edits.iter().any(|(_, edit)| match edit {
            SecretEdit::Unchanged { stored } => *stored && renamed,
            SecretEdit::Set(_) | SecretEdit::Clear => true,
        })
    }

    /// Carry out the password edits of a saved network. `old_name` is the
    /// network's name before the save (`None` for a new network); passwords
    /// that weren't changed move along with a rename.
    pub fn save(
        &self,
        old_name: Option<&str>,
        name: &str,
        edits: &[(SecretKind, SecretEdit)],
    ) -> Result<(), String> {
        let renamed = old_name.filter(|old| !old.eq_ignore_ascii_case(name));
        for (kind, edit) in edits {
            match edit {
                // Looked up even when the form saw nothing stored: it may
                // have been opened while the passwords were locked.
                SecretEdit::Unchanged { .. } => {
                    if let Some(old) = renamed
                        && let Some(value) = self.store.get(old, *kind)?
                    {
                        self.put(name, *kind, &value)?;
                        self.remove(old, *kind)?;
                    }
                }
                SecretEdit::Set(value) if !value.is_empty() => {
                    self.put(name, *kind, value)?;
                    if let Some(old) = renamed {
                        self.remove(old, *kind)?;
                    }
                }
                SecretEdit::Set(_) | SecretEdit::Clear => {
                    self.remove(name, *kind)?;
                    if let Some(old) = renamed {
                        self.remove(old, *kind)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Remove every password of a deleted network.
    pub fn delete_all(&self, name: &str) -> Result<(), String> {
        for kind in SecretKind::ALL
            .into_iter()
            .filter(|k| k.table() == "network")
        {
            self.remove(name, kind)?;
        }
        Ok(())
    }

    fn put(&self, network: &str, kind: SecretKind, value: &str) -> Result<(), String> {
        self.store
            .set(network, kind, value)
            .map_err(|e| format!("Couldn't save the {}: {e}", kind.label()))
    }

    fn remove(&self, network: &str, kind: SecretKind) -> Result<(), String> {
        self.store
            .delete(network, kind)
            .map_err(|e| format!("Couldn't remove the {}: {e}", kind.label()))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::secret_store::MemoryStore;
    use crate::{NetworksFile, parse};

    #[test]
    fn built_in_layouts_match_their_contracts() {
        for form in [
            network_form(&CertsFile::default()),
            identity_form(),
            messages_form(),
            logging_form(),
            privacy_form(),
            passwords_form(),
        ] {
            match form {
                Ok(form) => assert!(form.findings.is_empty(), "{:?}", form.findings),
                Err(findings) => {
                    let list: Vec<String> = findings.iter().map(ToString::to_string).collect();
                    panic!("broken built-in layout:\n{}", list.join("\n"));
                }
            }
        }
    }

    const SAMPLE: &str = r##"
[identity]
nick = "alice"
alt_nicks = ["alice_", "alice__"]

[[network]]
name = "Example"
servers = [{ host = "irc.example.org" }, { host = "irc2.example.org", port = 6667, tls = false }]
autoconnect = true
nick = "alice2"
login = "sasl-plain"
sasl_username = "acct"
sasl_required = true
autojoin = ["#one", { channel = "#two", key = "k" }]
user_modes = "+iw-x"
connect_commands = ["/msg HostServ ON", "/mode $nick +R"]
reconnect = false
throttle = false
log = false
restore_session = false
accept_invalid_cert = true
encoding = "latin1"
"##;

    fn sample() -> NetworksFile {
        parse(SAMPLE, Path::new("networks.toml")).unwrap().value
    }

    #[test]
    fn network_round_trip() {
        let form = network_form(&CertsFile::default()).unwrap();
        let file = sample();
        let entry = &file.networks[0];
        let store = MemoryStore::default();
        store
            .set("example", SecretKind::SaslPassword, "pw")
            .unwrap();
        let values = network_values(entry, &Secrets::new(Some(&store)));
        let mut draft = form.draft(values);
        assert!(form.errors(&draft).is_empty(), "{:?}", form.errors(&draft));
        assert_eq!(&network_entry(&draft), entry);
        assert_eq!(entry.connect_commands.len(), 2);
        // User modes need signs.
        draft.set("user_modes", Value::str("iw"));
        assert_eq!(form.errors(&draft)[0].field, "user_modes");
        draft.set("user_modes", Value::str("+iw"));
        assert_eq!(
            draft.get("sasl_password"),
            &Value::Secret(SecretEdit::Unchanged { stored: true })
        );
        assert_eq!(
            draft.get("server_password"),
            &Value::Secret(SecretEdit::Unchanged { stored: false })
        );
    }

    #[test]
    fn new_network_needs_name_server_and_password() {
        let form = network_form(&CertsFile::default()).unwrap();
        let empty = MemoryStore::default();
        let mut draft = form.draft(network_values(
            &NetworkEntry::new(""),
            &Secrets::new(Some(&empty)),
        ));
        let fields: Vec<_> = form.errors(&draft).into_iter().map(|e| e.field).collect();
        assert_eq!(fields, ["name", "servers"]);

        draft.set("name", Value::str("Test"));
        draft.add_record(form.contract.field("servers").unwrap());
        draft.set_cell("servers", 0, "host", Value::str("irc.test"));
        draft.set("login", Value::str("sasl-plain"));
        let errs = form.errors(&draft);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(errs[0].field, "sasl_password");

        draft.set("sasl_password", Value::Secret(SecretEdit::Set("pw".into())));
        draft.set("encoding", Value::str("klingon"));
        assert_eq!(form.errors(&draft)[0].field, "encoding");
        draft.set("encoding", Value::str(""));
        assert!(form.errors(&draft).is_empty());
        let entry = network_entry(&draft);
        assert_eq!(entry.servers[0].port(), 6697);
        assert_eq!(entry.login, Login::SaslPlain);
    }

    #[test]
    fn privacy_round_trip() {
        let form = privacy_form().unwrap();
        let s = SettingsFile {
            ctcp: CtcpSettings {
                version_reply: VersionReply::NoReply,
                time_reply: true,
            },
            flood: FloodSettings {
                ctcp_count: 3,
                ctcp_seconds: 60,
            },
            ..SettingsFile::default()
        };
        let mut draft = form.draft(privacy_values(&s));
        assert!(form.errors(&draft).is_empty());
        assert_eq!(
            privacy_entry(&draft, &SettingsFile::default()),
            (s.ctcp, s.flood)
        );
        draft.set("ctcp_count", Value::Int(0));
        assert!(!form.errors(&draft).is_empty());
    }

    #[test]
    fn messages_round_trip() {
        let form = messages_form().unwrap();
        let s = SettingsFile {
            display: DisplaySettings {
                notice_target: NoticeTarget::Server,
                reply_target: ReplyTarget::Server,
                show_typing: false,
                ..DisplaySettings::default()
            },
            input: InputSettings {
                send_typing: false,
                ban_type: BanType::Domain,
            },
            ..SettingsFile::default()
        };
        let mut draft = form.draft(messages_values(&s));
        assert!(form.errors(&draft).is_empty());
        assert_eq!(
            messages_entry(&draft, &SettingsFile::default()),
            (s.display, s.input)
        );
        draft.set("notice_target", Value::str("current"));
        assert_eq!(
            messages_entry(&draft, &s).0.notice_target,
            NoticeTarget::Current
        );
    }

    #[test]
    fn logging_round_trip() {
        let form = logging_form().unwrap();
        let s = SettingsFile {
            display: DisplaySettings {
                replay_lines: 200,
                ..DisplaySettings::default()
            },
            buffers: BufferSettings {
                restore_session: true,
            },
            log: LogSettings {
                raw: false,
                queries: false,
                raw_keep_days: 0,
                chat_keep_days: 365,
                ..LogSettings::default()
            },
            ..SettingsFile::default()
        };
        let mut draft = form.draft(logging_values(&s));
        assert!(form.errors(&draft).is_empty(), "{:?}", form.errors(&draft));
        assert_eq!(logging_entry(&draft, &SettingsFile::default()), s);
        draft.set("scrollback_lines", Value::Int(5));
        assert_eq!(form.errors(&draft)[0].field, "scrollback_lines");
        draft.set("scrollback_lines", Value::Empty);
        assert_eq!(form.errors(&draft)[0].field, "scrollback_lines");
    }

    #[test]
    fn identity_round_trip() {
        let form = identity_form().unwrap();
        let id = sample().identity;
        let draft = form.draft(identity_values(&id));
        assert_eq!(identity_entry(&draft), id);
    }

    #[test]
    fn name_must_be_unique() {
        let others = ["Libera.Chat", "OFTC"];
        assert!(check_network_name("oftc", others.into_iter()).is_some());
        assert!(check_network_name("Rizon", others.into_iter()).is_none());
    }

    #[test]
    fn secrets_go_to_the_store_and_follow_renames() {
        let store = MemoryStore::default();
        let sasl = SecretKind::SaslPassword;
        let writer = SecretWriter { store: &store };
        writer
            .save(Some("Net"), "Net", &[(sasl, SecretEdit::Set("new".into()))])
            .unwrap();
        assert_eq!(store.get("net", sasl).unwrap().as_deref(), Some("new"));

        writer
            .save(
                Some("Net"),
                "Renamed",
                &[(sasl, SecretEdit::Unchanged { stored: true })],
            )
            .unwrap();
        assert_eq!(store.get("renamed", sasl).unwrap().as_deref(), Some("new"));
        assert_eq!(store.get("net", sasl).unwrap(), None);

        // Only the case changed: the entry stays where it is.
        writer
            .save(
                Some("Renamed"),
                "RENAMED",
                &[(sasl, SecretEdit::Unchanged { stored: true })],
            )
            .unwrap();
        assert_eq!(store.get("renamed", sasl).unwrap().as_deref(), Some("new"));

        // The form was opened while locked, so it saw nothing stored: the
        // password still follows the rename.
        writer
            .save(
                Some("Renamed"),
                "Again",
                &[(sasl, SecretEdit::Unchanged { stored: false })],
            )
            .unwrap();
        assert_eq!(store.get("again", sasl).unwrap().as_deref(), Some("new"));
        writer
            .save(
                Some("Again"),
                "Renamed",
                &[(sasl, SecretEdit::Unchanged { stored: true })],
            )
            .unwrap();

        writer
            .save(Some("Renamed"), "Renamed", &[(sasl, SecretEdit::Clear)])
            .unwrap();
        assert_eq!(store.get("renamed", sasl).unwrap(), None);

        store.set("gone", sasl, "pw").unwrap();
        writer.delete_all("Gone").unwrap();
        assert!(store.entries().unwrap().is_empty());
    }

    #[test]
    fn which_edits_need_the_store() {
        let sasl = SecretKind::SaslPassword;
        let unchanged = [(sasl, SecretEdit::Unchanged { stored: true })];
        assert!(!SecretWriter::touches_store(Some("A"), "a", &unchanged));
        assert!(SecretWriter::touches_store(Some("A"), "B", &unchanged));
        let none = [(sasl, SecretEdit::Unchanged { stored: false })];
        assert!(!SecretWriter::touches_store(Some("A"), "B", &none));
        assert!(SecretWriter::touches_store(
            None,
            "A",
            &[(sasl, SecretEdit::Clear)]
        ));
    }
}
