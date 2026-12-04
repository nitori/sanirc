//! Writing configuration back without destroying the user's file: only keys
//! whose value changed are rewritten; comments, unknown keys and order stay
//! (`docs/client/configuration/storage.md#write-semantics`).

use std::path::Path;

use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, Value};

use crate::networks::{AutoJoin, Identity, Login, NetworkEntry, NetworksFile, Server};
use crate::secret_store::SecretKind;
use crate::settings::{
    BufferSettings, CtcpSettings, DisplaySettings, FloodSettings, InputSettings, JoinPartMode,
    LogSettings, SecretsSettings, SettingsFile, StoreKind, settings_template,
};
use crate::{ChannelsFile, NotifyFile, Paths, SecretsFile, networks_template, parse};

/// A TOML document being edited.
pub struct TomlDoc(DocumentMut);

impl TomlDoc {
    pub fn parse(text: &str) -> Result<Self, String> {
        text.parse::<DocumentMut>()
            .map(Self)
            .map_err(|e| e.to_string())
    }

    pub fn text(&self) -> String {
        self.0.to_string()
    }

    // ------------------------------------------------------- networks.toml

    /// Write the fields of `[identity]` that differ between `old` and `new`.
    pub fn set_identity(&mut self, old: &Identity, new: &Identity) -> Result<(), String> {
        if !self.0.contains_key("identity") {
            // Before the [[network]] tables, where people look for it.
            let first = self
                .0
                .iter()
                .filter_map(|(_, item)| table_position(item))
                .min()
                .unwrap_or(0);
            let mut table = Table::new();
            table.set_position(Some(first - 1));
            self.0.insert("identity", Item::Table(table));
        }
        let table = self.0["identity"]
            .as_table_like_mut()
            .ok_or("`identity` is not a table")?;
        if old.nick != new.nick {
            set(table, "nick", new.nick.as_deref().map(Value::from));
        }
        if old.alt_nicks != new.alt_nicks {
            set(
                table,
                "alt_nicks",
                new.alt_nicks.as_deref().map(string_array),
            );
        }
        if old.username != new.username {
            set(table, "username", new.username.as_deref().map(Value::from));
        }
        if old.realname != new.realname {
            set(table, "realname", new.realname.as_deref().map(Value::from));
        }
        Ok(())
    }

    /// Update the network that was `old` (found by its name), or add `new`
    /// at the end if `old` is `None`.
    pub fn upsert_network(
        &mut self,
        old: Option<&NetworkEntry>,
        new: &NetworkEntry,
    ) -> Result<(), String> {
        let networks = self.networks()?;
        let index = old.and_then(|o| find_network(networks, &o.name));
        let (table, before) = match index {
            Some(i) => (networks.get_mut(i).expect("index from find"), old),
            None => {
                networks.push(Table::new());
                (networks.iter_mut().last().expect("just pushed"), None)
            }
        };
        write_network(table, before, new);
        Ok(())
    }

    /// Remove the network with this name. Returns whether it was there.
    pub fn remove_network(&mut self, name: &str) -> Result<bool, String> {
        let networks = self.networks()?;
        match find_network(networks, name) {
            Some(i) => {
                networks.remove(i);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn networks(&mut self) -> Result<&mut toml_edit::ArrayOfTables, String> {
        self.0
            .entry("network")
            .or_insert(Item::ArrayOfTables(Default::default()))
            .as_array_of_tables_mut()
            .ok_or_else(|| {
                "networks are written as an inline array; sanirc can only edit [[network]] tables"
                    .to_string()
            })
    }

    // ------------------------------------------------------- channels.toml

    fn channel_entries(&mut self) -> Result<&mut toml_edit::ArrayOfTables, String> {
        self.0
            .entry("channel")
            .or_insert(Item::ArrayOfTables(Default::default()))
            .as_array_of_tables_mut()
            .ok_or_else(|| {
                "channels are written as an inline array; sanirc can only edit [[channel]] tables"
                    .to_string()
            })
    }

    /// Set (`Some`) or remove (`None`) the `joinpart` option of `channel` on
    /// `network`. `is_channel` tells whether a stored channel name is this
    /// channel (the casemapping is the connection's). An entry left without
    /// options goes away.
    pub fn set_channel_joinpart(
        &mut self,
        network: &str,
        channel: &str,
        is_channel: impl Fn(&str) -> bool,
        mode: Option<JoinPartMode>,
    ) -> Result<(), String> {
        let entries = self.channel_entries()?;
        let index = entries.iter().position(|t| {
            str_key(t, "network").is_some_and(|n| n.eq_ignore_ascii_case(network))
                && str_key(t, "channel").is_some_and(&is_channel)
        });
        let index = match (index, mode) {
            (Some(i), _) => i,
            (None, None) => return Ok(()),
            (None, Some(_)) => {
                let mut t = Table::new();
                t.insert("network", toml_edit::value(network));
                t.insert("channel", toml_edit::value(channel));
                entries.push(t);
                entries.len() - 1
            }
        };
        let table = entries.get_mut(index).expect("index from position or push");
        set(table, "joinpart", mode.map(|m| Value::from(m.name())));
        let has_options = table.iter().any(|(k, _)| k != "network" && k != "channel");
        if !has_options {
            entries.remove(index);
        }
        Ok(())
    }

    /// The network `old` was renamed to `new`: its channels' entries follow.
    pub fn rename_channels_network(&mut self, old: &str, new: &str) -> Result<(), String> {
        for t in self.channel_entries()?.iter_mut() {
            if str_key(t, "network").is_some_and(|n| n.eq_ignore_ascii_case(old)) {
                t.insert("network", toml_edit::value(new));
            }
        }
        Ok(())
    }

    /// The network `name` was deleted: its channels' entries go too.
    pub fn remove_channels_network(&mut self, name: &str) -> Result<(), String> {
        self.channel_entries()?
            .retain(|t| !str_key(t, "network").is_some_and(|n| n.eq_ignore_ascii_case(name)));
        Ok(())
    }

    // --------------------------------------------------------- notify.toml

    fn notify_entries(&mut self) -> Result<&mut toml_edit::ArrayOfTables, String> {
        self.0
            .entry("notify")
            .or_insert(Item::ArrayOfTables(Default::default()))
            .as_array_of_tables_mut()
            .ok_or_else(|| {
                "the notify list is written as an inline array; sanirc can only edit [[notify]] tables"
                    .to_string()
            })
    }

    /// Add `nick` to the notify list, watched on `networks` (empty: all),
    /// or change the networks of its entry.
    pub fn set_notify(&mut self, nick: &str, networks: &[String]) -> Result<(), String> {
        let entries = self.notify_entries()?;
        let index = entries.iter().position(|t| {
            t.get("nick")
                .and_then(Item::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(nick))
        });
        let table = match index {
            Some(i) => entries.get_mut(i).expect("index from position"),
            None => {
                let mut t = Table::new();
                t.insert("nick", toml_edit::value(nick));
                entries.push(t);
                entries.iter_mut().last().expect("just pushed")
            }
        };
        set(
            table,
            "networks",
            (!networks.is_empty()).then(|| string_array(networks)),
        );
        Ok(())
    }

    /// Remove `nick` from the notify list. Returns whether it was there.
    pub fn remove_notify(&mut self, nick: &str) -> Result<bool, String> {
        let entries = self.notify_entries()?;
        let before = entries.len();
        entries.retain(|t| {
            !t.get("nick")
                .and_then(Item::as_str)
                .is_some_and(|n| n.eq_ignore_ascii_case(nick))
        });
        Ok(entries.len() != before)
    }

    // -------------------------------------------------------- secrets.toml

    /// Set (`Some`) or remove (`None`) a password in `[network."<name>"]`,
    /// or a client certificate in `[cert."<id>"]` (see [`SecretKind::table`]).
    pub fn set_secret(
        &mut self,
        owner: &str,
        kind: SecretKind,
        value: Option<&str>,
    ) -> Result<(), String> {
        let name = kind.table();
        let owners = self
            .0
            .entry(name)
            .or_insert(Item::Table(Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| format!("`{name}` is not a table"))?;
        // Names match case-insensitively.
        let key = owners
            .iter()
            .map(|(k, _)| k.to_string())
            .find(|k| k.eq_ignore_ascii_case(owner));
        let key = match (key, value) {
            (Some(k), _) => k,
            (None, None) => return Ok(()),
            (None, Some(_)) => {
                owners.insert(owner, Item::Table(Table::new()));
                owner.to_string()
            }
        };
        let table = owners
            .get_mut(&key)
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| format!("`{name}.{key}` is not a table"))?;
        set(table, kind.key(), value.map(Value::from));
        if table.is_empty() {
            owners.remove(&key);
        }
        Ok(())
    }
}

fn table_position(item: &Item) -> Option<isize> {
    match item {
        Item::Table(t) => t.position(),
        Item::ArrayOfTables(a) => a.iter().filter_map(Table::position).min(),
        _ => None,
    }
}

/// A string value of a table.
fn str_key<'a>(table: &'a Table, key: &str) -> Option<&'a str> {
    table.get(key).and_then(Item::as_str)
}

fn find_network(networks: &toml_edit::ArrayOfTables, name: &str) -> Option<usize> {
    networks.iter().position(|t| {
        t.get("name")
            .and_then(Item::as_str)
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    })
}

/// Set or remove one key, keeping the comment after an existing value.
fn set(table: &mut dyn TableLike, key: &str, value: Option<Value>) {
    match value {
        None => {
            table.remove(key);
        }
        Some(mut value) => match table.get_mut(key).and_then(Item::as_value_mut) {
            Some(old) => {
                let decor = old.decor().clone();
                *value.decor_mut() = decor;
                *old = value;
            }
            None => {
                table.insert(key, Item::Value(value));
            }
        },
    }
}

fn string_array(items: &[String]) -> Value {
    let mut a: Array = items.iter().map(String::as_str).collect();
    a.fmt();
    Value::Array(a)
}

fn inline_array(items: impl IntoIterator<Item = Value>) -> Value {
    let mut a = Array::new();
    for item in items {
        a.push(item);
    }
    a.fmt();
    Value::Array(a)
}

fn server_value(s: &Server) -> Value {
    let mut t = InlineTable::new();
    t.insert("host", s.host.as_str().into());
    if let Some(port) = s.port {
        t.insert("port", i64::from(port).into());
    }
    if !s.tls {
        t.insert("tls", false.into());
    }
    t.fmt();
    Value::InlineTable(t)
}

fn autojoin_value(a: &AutoJoin) -> Value {
    match a.key() {
        None => a.channel().into(),
        Some(key) => {
            let mut t = InlineTable::new();
            t.insert("channel", a.channel().into());
            t.insert("key", key.into());
            t.fmt();
            Value::InlineTable(t)
        }
    }
}

/// Write the fields that differ from `before` (all of them for a new entry).
/// Defaults are left out of the file.
fn write_network(t: &mut Table, before: Option<&NetworkEntry>, n: &NetworkEntry) {
    macro_rules! changed {
        ($f:ident) => {
            before.is_none_or(|b| b.$f != n.$f)
        };
    }
    let opt_str = |v: &Option<String>| v.as_deref().filter(|s| !s.is_empty()).map(Value::from);
    let flag = |v: bool, default: bool| (v != default).then(|| Value::from(v));

    if changed!(name) {
        set(t, "name", Some(n.name.as_str().into()));
    }
    if changed!(servers) {
        set(
            t,
            "servers",
            Some(inline_array(n.servers.iter().map(server_value))),
        );
    }
    if changed!(autoconnect) {
        set(t, "autoconnect", flag(n.autoconnect, false));
    }
    if changed!(nick) {
        set(t, "nick", opt_str(&n.nick));
    }
    if changed!(alt_nicks) {
        set(t, "alt_nicks", n.alt_nicks.as_deref().map(string_array));
    }
    if changed!(username) {
        set(t, "username", opt_str(&n.username));
    }
    if changed!(realname) {
        set(t, "realname", opt_str(&n.realname));
    }
    if changed!(login) {
        let v = (n.login != Login::None).then(|| n.login.name().into());
        set(t, "login", v);
    }
    if changed!(sasl_username) {
        set(t, "sasl_username", opt_str(&n.sasl_username));
    }
    if changed!(sasl_required) {
        set(t, "sasl_required", flag(n.sasl_required, false));
    }
    if changed!(oper_name) {
        set(t, "oper_name", opt_str(&n.oper_name));
    }
    if changed!(client_cert) {
        set(t, "client_cert", opt_str(&n.client_cert));
    }
    if changed!(autojoin) {
        let v =
            (!n.autojoin.is_empty()).then(|| inline_array(n.autojoin.iter().map(autojoin_value)));
        set(t, "autojoin", v);
    }
    if changed!(user_modes) {
        set(t, "user_modes", opt_str(&n.user_modes));
    }
    if changed!(connect_commands) {
        let v = (!n.connect_commands.is_empty()).then(|| string_array(&n.connect_commands));
        set(t, "connect_commands", v);
    }
    if changed!(reconnect) {
        set(t, "reconnect", flag(n.reconnect, true));
    }
    if changed!(throttle) {
        set(t, "throttle", flag(n.throttle, true));
    }
    if changed!(log) {
        set(t, "log", flag(n.log, true));
    }
    if changed!(restore_session) {
        set(t, "restore_session", n.restore_session.map(Value::from));
    }
    if changed!(joinpart) {
        set(t, "joinpart", n.joinpart.map(|m| Value::from(m.name())));
    }
    if changed!(log_folder) {
        set(t, "log_folder", opt_str(&n.log_folder));
    }
    if changed!(accept_invalid_cert) {
        set(t, "accept_invalid_cert", flag(n.accept_invalid_cert, false));
    }
    if changed!(encoding) {
        set(t, "encoding", opt_str(&n.encoding));
    }
}

// ------------------------------------------------------------------ files

/// Edit `networks.toml` (starting from the template if it doesn't exist),
/// check that the result still loads, and write it atomically. Returns the
/// new contents.
pub fn edit_networks(
    paths: &Paths,
    nick: &str,
    edit: impl FnOnce(&mut TomlDoc) -> Result<(), String>,
) -> Result<NetworksFile, String> {
    let path = paths.networks();
    let text = read_or(&path, || networks_template(nick))?;
    let mut doc = TomlDoc::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    edit(&mut doc)?;
    let text = doc.text();
    let file = parse::<NetworksFile>(&text, &path).map_err(|e| e.to_string())?;
    crate::write_atomic(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(file.value)
}

const NOTIFY_HEADER: &str = "# The notify list: nicks whose coming and going sanirc reports.\n\
# networks = [\"name\", …] limits an entry to those networks.\n\
version = 1\n";

/// Edit `notify.toml` like [`edit_networks`].
pub fn edit_notify(
    paths: &Paths,
    edit: impl FnOnce(&mut TomlDoc) -> Result<(), String>,
) -> Result<NotifyFile, String> {
    let path = paths.notify();
    let text = read_or(&path, || NOTIFY_HEADER.to_string())?;
    let mut doc = TomlDoc::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    edit(&mut doc)?;
    let text = doc.text();
    let file = parse::<NotifyFile>(&text, &path).map_err(|e| e.to_string())?;
    crate::write_atomic(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(file.value)
}

// The headers end with a key: comments alone would end up below the tables
// added after them.
const CHANNELS_HEADER: &str = "# Options for single channels; they override the network's and the global settings.\n\
# sanirc writes this file (a channel's context menu); network = the name in networks.toml.\n\
version = 1\n";

/// Edit `channels.toml` like [`edit_networks`].
pub fn edit_channels(
    paths: &Paths,
    edit: impl FnOnce(&mut TomlDoc) -> Result<(), String>,
) -> Result<ChannelsFile, String> {
    let path = paths.channels();
    let text = read_or(&path, || CHANNELS_HEADER.to_string())?;
    let mut doc = TomlDoc::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    edit(&mut doc)?;
    let text = doc.text();
    let file = parse::<ChannelsFile>(&text, &path).map_err(|e| e.to_string())?;
    crate::write_atomic(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(file.value)
}

const SECRETS_HEADER: &str = "# sanirc passwords in plain text (Settings → Passwords).\n\
# Keep this file private.\nversion = 1\n";

/// Set (`Some`) or remove (`None`) a password in a document in the schema
/// of `secrets.toml` (`text`, empty for a new one), returning the new text.
pub(crate) fn set_secret_in(
    text: &str,
    network: &str,
    kind: SecretKind,
    value: Option<&str>,
) -> Result<String, String> {
    let text = if text.is_empty() {
        "version = 1\n"
    } else {
        text
    };
    let mut doc = TomlDoc::parse(text)?;
    doc.set_secret(network, kind, value)?;
    Ok(doc.text())
}

/// Edit `secrets.toml` like [`edit_networks`]; it is created private (0600
/// on Unix) if it doesn't exist.
pub fn edit_secrets(
    paths: &Paths,
    edit: impl FnOnce(&mut TomlDoc) -> Result<(), String>,
) -> Result<(), String> {
    let path = paths.secrets();
    let text = read_or(&path, || SECRETS_HEADER.to_string())?;
    let mut doc = TomlDoc::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    edit(&mut doc)?;
    let text = doc.text();
    parse::<SecretsFile>(&text, &path).map_err(|e| e.to_string())?;
    crate::write_private(&path, &text).map_err(|e| format!("{}: {e}", path.display()))
}

impl TomlDoc {
    // ------------------------------------------------------- settings.toml

    /// Write the `[display]` keys that differ between `old` and `new`. Only
    /// non-default values are stored; an emptied `[display]` table goes away.
    pub fn set_display(
        &mut self,
        old: &DisplaySettings,
        new: &DisplaySettings,
    ) -> Result<(), String> {
        let d = DisplaySettings::default();
        self.edit_table("display", |s| {
            s.key(
                "notice_target",
                old.notice_target != new.notice_target,
                new.notice_target == d.notice_target,
                || new.notice_target.name().into(),
            );
            s.key(
                "reply_target",
                old.reply_target != new.reply_target,
                new.reply_target == d.reply_target,
                || new.reply_target.name().into(),
            );
            s.bool(
                "show_typing",
                old.show_typing,
                new.show_typing,
                d.show_typing,
            );
            s.key(
                "joinpart",
                old.joinpart != new.joinpart,
                new.joinpart == d.joinpart,
                || new.joinpart.name().into(),
            );
            s.key(
                "server_notice_target",
                old.server_notice_target != new.server_notice_target,
                new.server_notice_target == d.server_notice_target,
                || new.server_notice_target.name().into(),
            );
            s.int(
                "replay_lines",
                old.replay_lines,
                new.replay_lines,
                d.replay_lines,
            );
            s.int(
                "scrollback_lines",
                old.scrollback_lines,
                new.scrollback_lines,
                d.scrollback_lines,
            );
        })
    }

    /// Write the `[input]` keys that differ, like [`Self::set_display`].
    pub fn set_input(&mut self, old: &InputSettings, new: &InputSettings) -> Result<(), String> {
        let d = InputSettings::default();
        self.edit_table("input", |s| {
            s.bool(
                "send_typing",
                old.send_typing,
                new.send_typing,
                d.send_typing,
            );
            s.key(
                "ban_type",
                old.ban_type != new.ban_type,
                new.ban_type == d.ban_type,
                || new.ban_type.name().into(),
            );
        })
    }

    /// Write the `[ctcp]` keys that differ, like [`Self::set_display`].
    pub fn set_ctcp(&mut self, old: &CtcpSettings, new: &CtcpSettings) -> Result<(), String> {
        let d = CtcpSettings::default();
        self.edit_table("ctcp", |s| {
            s.key(
                "version_reply",
                old.version_reply != new.version_reply,
                new.version_reply == d.version_reply,
                || new.version_reply.name().into(),
            );
            s.bool("time_reply", old.time_reply, new.time_reply, d.time_reply);
        })
    }

    /// Write `[secrets] store` if it changed; unset removes the key.
    pub fn set_secrets(
        &mut self,
        old: &SecretsSettings,
        new: &SecretsSettings,
    ) -> Result<(), String> {
        self.edit_table("secrets", |s| {
            s.key("store", old.store != new.store, new.store.is_none(), || {
                new.store.map_or("", StoreKind::name).into()
            });
        })
    }

    /// Write the `[flood]` keys that differ, like [`Self::set_display`].
    pub fn set_flood(&mut self, old: &FloodSettings, new: &FloodSettings) -> Result<(), String> {
        let d = FloodSettings::default();
        self.edit_table("flood", |s| {
            s.int("ctcp_count", old.ctcp_count, new.ctcp_count, d.ctcp_count);
            s.int(
                "ctcp_seconds",
                old.ctcp_seconds,
                new.ctcp_seconds,
                d.ctcp_seconds,
            );
        })
    }

    /// Write the `[buffers]` keys that differ, like [`Self::set_display`].
    pub fn set_buffers(
        &mut self,
        old: &BufferSettings,
        new: &BufferSettings,
    ) -> Result<(), String> {
        let d = BufferSettings::default();
        self.edit_table("buffers", |s| {
            s.bool(
                "restore_session",
                old.restore_session,
                new.restore_session,
                d.restore_session,
            );
        })
    }

    /// Write the `[log]` keys that differ between `old` and `new`, like
    /// [`Self::set_display`].
    pub fn set_log(&mut self, old: &LogSettings, new: &LogSettings) -> Result<(), String> {
        let d = LogSettings::default();
        self.edit_table("log", |s| {
            s.bool("enabled", old.enabled, new.enabled, d.enabled);
            s.bool("queries", old.queries, new.queries, d.queries);
            s.int(
                "chat_max_size",
                old.chat_max_size,
                new.chat_max_size,
                d.chat_max_size,
            );
            s.int(
                "chat_keep_days",
                old.chat_keep_days,
                new.chat_keep_days,
                d.chat_keep_days,
            );
            s.bool("raw", old.raw, new.raw, d.raw);
            s.int(
                "raw_max_size",
                old.raw_max_size,
                new.raw_max_size,
                d.raw_max_size,
            );
            s.int(
                "raw_keep_days",
                old.raw_keep_days,
                new.raw_keep_days,
                d.raw_keep_days,
            );
        })
    }

    /// Edit a settings table; it's created when needed and removed when it ends
    /// up empty (only non-default values are stored).
    fn edit_table(
        &mut self,
        name: &str,
        edit: impl FnOnce(&mut SettingsTable),
    ) -> Result<(), String> {
        if !self.0.contains_key(name) {
            self.0.insert(name, Item::Table(Table::new()));
        }
        let table = self.0[name]
            .as_table_like_mut()
            .ok_or_else(|| format!("`{name}` is not a table"))?;
        edit(&mut SettingsTable(table));
        if table.is_empty() {
            self.0.remove(name);
        }
        Ok(())
    }
}

/// A settings table being written: changed keys only, defaults removed.
struct SettingsTable<'a>(&'a mut dyn TableLike);

impl SettingsTable<'_> {
    fn key(&mut self, key: &str, changed: bool, is_default: bool, value: impl FnOnce() -> Value) {
        if changed {
            set(self.0, key, (!is_default).then(value));
        }
    }

    fn bool(&mut self, key: &str, old: bool, new: bool, default: bool) {
        self.key(key, old != new, new == default, || Value::from(new));
    }

    fn int(&mut self, key: &str, old: u32, new: u32, default: u32) {
        self.key(key, old != new, new == default, || {
            Value::from(i64::from(new))
        });
    }
}

/// Edit `settings.toml` like [`edit_networks`], starting from the template if
/// it doesn't exist.
pub fn edit_settings(
    paths: &Paths,
    edit: impl FnOnce(&mut TomlDoc) -> Result<(), String>,
) -> Result<SettingsFile, String> {
    let path = paths.settings();
    let text = read_or(&path, settings_template)?;
    let mut doc = TomlDoc::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    edit(&mut doc)?;
    let text = doc.text();
    let file = parse::<SettingsFile>(&text, &path).map_err(|e| e.to_string())?;
    crate::write_atomic(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(file.value)
}

fn read_or(path: &Path, default: impl FnOnce() -> String) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{NoticeTarget, ReplyTarget};

    #[test]
    fn notify_entries_are_added_changed_and_removed() {
        let mut doc = TomlDoc::parse(&format!(
            "{NOTIFY_HEADER}\n[[notify]]\nnick = \"bob\" # pal\n"
        ))
        .unwrap();
        doc.set_notify("carol", &["libera".into()]).unwrap();
        // The same nick in another case: its entry, changed (the comment stays).
        doc.set_notify("BOB", &[]).unwrap();
        doc.set_notify("dave", &[]).unwrap();
        assert!(doc.remove_notify("Dave").unwrap());
        assert!(!doc.remove_notify("nobody").unwrap());
        let text = doc.text();
        assert!(text.contains("nick = \"bob\" # pal"), "{text}");
        let file: NotifyFile = toml::from_str(&text).unwrap();
        assert_eq!(file.nicks_for(Some("libera")), ["bob", "carol"]);
        assert_eq!(file.nicks_for(Some("oftc")), ["bob"]);
        assert_eq!(file.entries.len(), 2);
    }

    #[test]
    fn headers_stay_at_the_top() {
        let mut doc = TomlDoc::parse(NOTIFY_HEADER).unwrap();
        doc.set_notify("bob", &[]).unwrap();
        assert!(doc.text().starts_with(NOTIFY_HEADER), "{}", doc.text());
        let mut doc = TomlDoc::parse(CHANNELS_HEADER).unwrap();
        doc.set_channel_joinpart("a", "#b", |c| c == "#b", Some(JoinPartMode::Hide))
            .unwrap();
        assert!(doc.text().starts_with(CHANNELS_HEADER), "{}", doc.text());
    }

    #[test]
    fn channel_options_are_set_renamed_and_removed() {
        let lower = |name: &'static str| move |c: &str| c.to_ascii_lowercase() == name;
        let mut doc = TomlDoc::parse(CHANNELS_HEADER).unwrap();
        doc.set_channel_joinpart("Libera", "#Rust", lower("#rust"), Some(JoinPartMode::Show))
            .unwrap();
        let mut doc = TomlDoc::parse(&doc.text().replace("\"show\"", "\"show\" # busy")).unwrap();
        // The same channel in another case: its entry, changed (the comment stays).
        doc.set_channel_joinpart("libera", "#rust", lower("#rust"), Some(JoinPartMode::Hide))
            .unwrap();
        doc.set_channel_joinpart("OFTC", "#tor", lower("#tor"), Some(JoinPartMode::Show))
            .unwrap();
        // Back to the network's setting: nothing to add.
        doc.set_channel_joinpart("OFTC", "#new", lower("#new"), None)
            .unwrap();
        let text = doc.text();
        assert!(text.contains("joinpart = \"hide\" # busy"), "{text}");
        let file: ChannelsFile = toml::from_str(&text).unwrap();
        assert_eq!(file.entries.len(), 2);
        assert_eq!(
            file.find("libera", lower("#rust")).unwrap().joinpart,
            Some(JoinPartMode::Hide)
        );

        doc.rename_channels_network("oftc", "OFTC.net").unwrap();
        // An entry left without options goes away.
        doc.set_channel_joinpart("Libera", "#rust", lower("#rust"), None)
            .unwrap();
        let file: ChannelsFile = toml::from_str(&doc.text()).unwrap();
        assert_eq!(file.entries.len(), 1);
        assert_eq!(file.entries[0].network, "OFTC.net");

        doc.remove_channels_network("oftc.NET").unwrap();
        let file: ChannelsFile = toml::from_str(&doc.text()).unwrap();
        assert!(file.entries.is_empty());
        assert!(doc.text().starts_with(CHANNELS_HEADER));
    }

    const FILE: &str = r#"# My networks
version = 1

[[network]]
name = "Libera.Chat"   # the big one
servers = [{ host = "irc.libera.chat" }]
login = "sasl-plain"
custom_key = "kept"

# A comment before OFTC
[[network]]
name = "OFTC"
servers = [{ host = "irc.oftc.net" }]
"#;

    fn entries(text: &str) -> NetworksFile {
        parse::<NetworksFile>(text, Path::new("n.toml"))
            .unwrap()
            .value
    }

    #[test]
    fn joinpart_is_written_and_cleared() {
        let file = entries(FILE);
        let mut doc = TomlDoc::parse(FILE).unwrap();
        let before = file.networks[1].clone();
        let after = NetworkEntry {
            joinpart: Some(JoinPartMode::Hide),
            ..before.clone()
        };
        doc.upsert_network(Some(&before), &after).unwrap();
        let text = doc.text();
        assert!(text.ends_with("joinpart = \"hide\"\n"), "{text}");
        assert_eq!(entries(&text).networks[1], after);
        doc.upsert_network(Some(&after), &before).unwrap();
        assert_eq!(doc.text(), FILE);
    }

    #[test]
    fn log_folder_is_written_and_cleared_alone() {
        let file = entries(FILE);
        let mut doc = TomlDoc::parse(FILE).unwrap();
        let before = file.networks[1].clone();
        let after = NetworkEntry {
            log_folder: Some("OFTC-old".into()),
            ..before.clone()
        };
        doc.upsert_network(Some(&before), &after).unwrap();
        let text = doc.text();
        assert!(
            text.contains("name = \"OFTC\"\nservers = [{ host = \"irc.oftc.net\" }]\nlog_folder = \"OFTC-old\""),
            "{text}"
        );
        assert_eq!(entries(&text).networks[1], after);
        doc.upsert_network(Some(&after), &before).unwrap();
        assert_eq!(doc.text(), FILE);
    }

    #[test]
    fn unchanged_entry_writes_nothing() {
        let file = entries(FILE);
        let mut doc = TomlDoc::parse(FILE).unwrap();
        let e = &file.networks[0];
        doc.upsert_network(Some(e), e).unwrap();
        assert_eq!(doc.text(), FILE);
    }

    #[test]
    fn changes_keep_comments_and_unknown_keys() {
        let file = entries(FILE);
        let mut doc = TomlDoc::parse(FILE).unwrap();
        let old = &file.networks[0];
        let mut new = old.clone();
        new.name = "Libera".into();
        new.autoconnect = true;
        new.login = Login::None;
        new.servers.push(Server {
            host: "irc.eu.libera.chat".into(),
            port: Some(6697),
            tls: true,
        });
        new.autojoin = vec![
            AutoJoin::Channel("#libera".into()),
            AutoJoin::Keyed {
                channel: "#secret".into(),
                key: Some("k".into()),
            },
        ];
        new.throttle = false;
        doc.upsert_network(Some(old), &new).unwrap();
        let text = doc.text();
        assert!(text.starts_with("# My networks\n"), "{text}");
        assert!(text.contains("name = \"Libera\"   # the big one"), "{text}");
        assert!(text.contains("custom_key = \"kept\""), "{text}");
        assert!(text.contains("# A comment before OFTC"), "{text}");
        assert!(!text.contains("login"), "default removed: {text}");
        assert!(
            text.contains(
                "servers = [{ host = \"irc.libera.chat\" }, { host = \"irc.eu.libera.chat\", port = 6697 }]"
            ),
            "{text}"
        );
        assert!(
            text.contains("autojoin = [\"#libera\", { channel = \"#secret\", key = \"k\" }]"),
            "{text}"
        );
        let reread = entries(&text);
        assert_eq!(reread.networks[0], new);
        assert_eq!(reread.networks[1].name, "OFTC");
    }

    #[test]
    fn add_and_remove_networks() {
        let mut doc = TomlDoc::parse(FILE).unwrap();
        let mut new = NetworkEntry::new("Rizon");
        new.servers.push(Server {
            host: "irc.rizon.net".into(),
            port: None,
            tls: true,
        });
        doc.upsert_network(None, &new).unwrap();
        assert!(doc.remove_network("oftc").unwrap());
        assert!(!doc.remove_network("nope").unwrap());
        let text = doc.text();
        let file = entries(&text);
        let names: Vec<_> = file.networks.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Libera.Chat", "Rizon"]);
        assert_eq!(file.networks[1], new);
        assert!(
            text.ends_with(
                "[[network]]\nname = \"Rizon\"\nservers = [{ host = \"irc.rizon.net\" }]\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn identity_is_created_before_networks() {
        let mut doc = TomlDoc::parse(FILE).unwrap();
        let new = Identity {
            nick: Some("alice".into()),
            alt_nicks: Some(vec!["alice_".into()]),
            ..Identity::default()
        };
        doc.set_identity(&Identity::default(), &new).unwrap();
        let text = doc.text();
        let ident = text.find("[identity]").expect(&text);
        assert!(ident < text.find("[[network]]").unwrap(), "{text}");
        assert!(text.contains("alt_nicks = [\"alice_\"]"), "{text}");
        assert_eq!(entries(&text).identity, new);

        // Clearing a value removes the key.
        let mut doc = TomlDoc::parse(&text).unwrap();
        let cleared = Identity {
            alt_nicks: None,
            ..new.clone()
        };
        doc.set_identity(&new, &cleared).unwrap();
        assert!(!doc.text().contains("alt_nicks"));
    }

    #[test]
    fn secrets_set_and_remove() {
        let mut doc = TomlDoc::parse(
            "# header\nversion = 1\n\n[network.\"Libera.Chat\"]\nsasl_password = \"old\"\n",
        )
        .unwrap();
        doc.set_secret("libera.chat", SecretKind::SaslPassword, Some("new"))
            .unwrap();
        doc.set_secret("OFTC", SecretKind::ServerPassword, Some("pw"))
            .unwrap();
        let file: SecretsFile = toml::from_str(&doc.text()).unwrap();
        assert_eq!(
            file.get("Libera.Chat", SecretKind::SaslPassword),
            Some("new")
        );
        assert_eq!(file.get("oftc", SecretKind::ServerPassword), Some("pw"));

        doc.set_secret("LIBERA.CHAT", SecretKind::SaslPassword, None)
            .unwrap();
        doc.set_secret("missing", SecretKind::SaslPassword, None)
            .unwrap();
        let text = doc.text();
        assert!(!text.contains("Libera"), "empty table removed: {text}");
        assert!(text.starts_with("# header"), "{text}");
    }

    #[test]
    fn edit_files_on_disk() {
        let dir = std::env::temp_dir().join(format!("sanirc-edit-{}", std::process::id()));
        let paths = Paths::at(dir.clone());
        // No file yet: starts from the template.
        let file = edit_networks(&paths, "alice", |doc| {
            doc.upsert_network(None, &NetworkEntry::new("Test"))
        })
        .unwrap();
        assert!(file.find("test").is_some());
        assert!(file.find("Libera.Chat").is_some(), "template networks kept");
        let text = std::fs::read_to_string(paths.networks()).unwrap();
        assert!(text.starts_with("# sanirc network list."), "{text}");

        // An edit that would make the file unloadable is refused.
        let err = edit_networks(&paths, "alice", |doc| {
            doc.0.insert("version", toml_edit::value("not a number"));
            Ok(())
        })
        .unwrap_err();
        assert!(err.contains("version"), "{err}");
        assert_eq!(std::fs::read_to_string(paths.networks()).unwrap(), text);

        edit_secrets(&paths, |doc| {
            doc.set_secret("Test", SecretKind::SaslPassword, Some("pw"))
        })
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(paths.secrets())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn password_store_setting() {
        let dir = std::env::temp_dir().join(format!("sanirc-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::at(dir.clone());
        let unset = SecretsSettings::default();
        let encrypted = SecretsSettings {
            store: Some(StoreKind::Encrypted),
        };
        let file = edit_settings(&paths, |doc| doc.set_secrets(&unset, &encrypted)).unwrap();
        assert_eq!(file.secrets, encrypted);
        let text = std::fs::read_to_string(paths.settings()).unwrap();
        assert!(text.contains("[secrets]\nstore = \"encrypted\""), "{text}");
        let file = edit_settings(&paths, |doc| doc.set_secrets(&encrypted, &unset)).unwrap();
        assert_eq!(file.secrets, unset);

        // The default when unset.
        assert_eq!(StoreKind::effective(None, false, true), StoreKind::Keyring);
        assert_eq!(
            StoreKind::effective(None, false, false),
            StoreKind::Encrypted
        );
        assert_eq!(StoreKind::effective(None, true, true), StoreKind::Encrypted);
        assert_eq!(
            StoreKind::effective(Some(StoreKind::Plain), true, true),
            StoreKind::Plain
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn display_settings_store_only_non_defaults() {
        let dir = std::env::temp_dir().join(format!("sanirc-settings-{}", std::process::id()));
        let paths = Paths::at(dir.clone());
        let default = DisplaySettings::default();
        let changed = DisplaySettings {
            notice_target: NoticeTarget::Current,
            reply_target: ReplyTarget::Server,
            ..default
        };
        let file = edit_settings(&paths, |doc| doc.set_display(&default, &changed)).unwrap();
        assert_eq!(file.display, changed);
        let text = std::fs::read_to_string(paths.settings()).unwrap();
        assert!(text.starts_with("# sanirc settings."), "{text}");
        assert!(
            text.contains("[display]\nnotice_target = \"current\""),
            "{text}"
        );

        // A comment next to a value survives a change of it.
        let commented = text.replace(
            "notice_target = \"current\"",
            "notice_target = \"current\" # mine",
        );
        std::fs::write(paths.settings(), commented).unwrap();
        let other = DisplaySettings {
            notice_target: NoticeTarget::Server,
            ..changed
        };
        edit_settings(&paths, |doc| doc.set_display(&changed, &other)).unwrap();
        let text = std::fs::read_to_string(paths.settings()).unwrap();
        assert!(text.contains("notice_target = \"server\" # mine"), "{text}");

        // Back to the defaults: the keys and the table go.
        edit_settings(&paths, |doc| doc.set_display(&other, &default)).unwrap();
        let text = std::fs::read_to_string(paths.settings()).unwrap();
        assert!(!text.contains("display"), "{text}");

        // [log]: numbers and booleans.
        let log = LogSettings {
            raw: false,
            chat_max_size: 25,
            ..LogSettings::default()
        };
        let file = edit_settings(&paths, |doc| doc.set_log(&LogSettings::default(), &log)).unwrap();
        assert_eq!(file.log, log);
        let text = std::fs::read_to_string(paths.settings()).unwrap();
        assert!(
            text.contains("[log]\nchat_max_size = 25\nraw = false"),
            "{text}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
