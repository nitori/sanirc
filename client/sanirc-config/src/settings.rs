//! `settings.toml`: global settings (`docs/client/configuration/settings.md`). Only
//! values that differ from the defaults are stored; keys are grouped in tables
//! by their dotted prefix (`display.notice_target` is `notice_target` in
//! `[display]`).

use serde::Deserialize;

pub const SETTINGS_VERSION: u32 = 1;

fn version() -> u32 {
    SETTINGS_VERSION
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SettingsFile {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    pub display: DisplaySettings,
    #[serde(default)]
    pub buffers: BufferSettings,
    #[serde(default)]
    pub log: LogSettings,
    #[serde(default)]
    pub input: InputSettings,
    #[serde(default)]
    pub ctcp: CtcpSettings,
    #[serde(default)]
    pub flood: FloodSettings,
    #[serde(default)]
    pub secrets: SecretsSettings,
}

/// `[secrets]`: where passwords are kept (`docs/client/configuration/storage.md#secrets`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SecretsSettings {
    /// Unset: [`StoreKind::effective`] picks the default.
    pub store: Option<StoreKind>,
}

/// `secrets.store`: one of the three password stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoreKind {
    /// The OS credential store.
    Keyring,
    /// `secrets.encrypted.toml`, unlocked with a master password.
    Encrypted,
    /// `secrets.toml`, plain text.
    Plain,
}

impl StoreKind {
    pub const ALL: [Self; 3] = [Self::Keyring, Self::Encrypted, Self::Plain];

    pub fn name(self) -> &'static str {
        match self {
            Self::Keyring => "keyring",
            Self::Encrypted => "encrypted",
            Self::Plain => "plain",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// For messages: "the OS keyring", …
    pub fn label(self) -> &'static str {
        match self {
            Self::Keyring => "the OS keyring",
            Self::Encrypted => "the encrypted file",
            Self::Plain => "the plain text file",
        }
    }

    /// The store in use: the setting, else the encrypted file for a
    /// portable copy, else the keyring if the system has one, else the
    /// encrypted file.
    pub fn effective(setting: Option<Self>, portable: bool, keyring_available: bool) -> Self {
        match setting {
            Some(kind) => kind,
            None if portable || !keyring_available => Self::Encrypted,
            None => Self::Keyring,
        }
    }
}

impl Default for SettingsFile {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            display: DisplaySettings::default(),
            buffers: BufferSettings::default(),
            log: LogSettings::default(),
            input: InputSettings::default(),
            ctcp: CtcpSettings::default(),
            flood: FloodSettings::default(),
            secrets: SecretsSettings::default(),
        }
    }
}

/// `[ctcp]`: which CTCP requests are answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct CtcpSettings {
    pub version_reply: VersionReply,
    /// Answer TIME with the local time (and so the timezone).
    pub time_reply: bool,
}

/// `ctcp.version_reply`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionReply {
    /// Name, major.minor version and OS: "sanirc 0.1 (Windows)".
    #[default]
    Full,
    /// The name only.
    Minimal,
    /// Not answered.
    #[serde(rename = "none")]
    NoReply,
}

impl VersionReply {
    pub const ALL: [Self; 3] = [Self::Full, Self::Minimal, Self::NoReply];

    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Minimal => "minimal",
            Self::NoReply => "none",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// `[flood]`: limits on what others can make us do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct FloodSettings {
    /// More than this many CTCP requests within `ctcp_seconds`, and none are
    /// answered for that long.
    pub ctcp_count: u32,
    pub ctcp_seconds: u32,
}

impl Default for FloodSettings {
    fn default() -> Self {
        Self {
            ctcp_count: 5,
            ctcp_seconds: 30,
        }
    }
}

/// `[input]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct InputSettings {
    /// Tell others when we are typing (`+typing`).
    pub send_typing: bool,
    /// How `/ban <nick>` (and `/kickban`, `/unban`) build the mask.
    pub ban_type: BanType,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            send_typing: true,
            ban_type: BanType::default(),
        }
    }
}

/// `input.ban_type`: which part of a user a ban by nick matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BanType {
    /// `*!*@host`.
    #[default]
    Host,
    /// `*!*@*.example.com` (an address's /24, a cloak's /24).
    Domain,
    /// `*!*user@host`.
    UserHost,
    /// `*!*user@*.example.com`.
    UserDomain,
    /// `nick!*@*`.
    Nick,
}

impl BanType {
    pub const ALL: [Self; 5] = [
        Self::Host,
        Self::Domain,
        Self::UserHost,
        Self::UserDomain,
        Self::Nick,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Domain => "domain",
            Self::UserHost => "user-host",
            Self::UserDomain => "user-domain",
            Self::Nick => "nick",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// `[buffers]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BufferSettings {
    /// Reopen the channels (rejoining them) and queries that were open at the
    /// last exit. Each network can override it (`restore_session` in
    /// `networks.toml`).
    pub restore_session: bool,
}

/// An integer setting's range: values outside are reported and clamped.
#[derive(Clone, Copy, Debug)]
pub struct IntRange {
    pub key: &'static str,
    pub min: u32,
    pub max: u32,
}

impl IntRange {
    pub fn clamp(&self, v: u32) -> u32 {
        v.clamp(self.min, self.max)
    }

    fn check(&self, v: u32, out: &mut Vec<String>) {
        if v < self.min || v > self.max {
            out.push(format!(
                "{} = {v} is outside {}–{}; using {}",
                self.key,
                self.min,
                self.max,
                self.clamp(v)
            ));
        }
    }
}

pub const REPLAY_LINES: IntRange = IntRange {
    key: "display.replay_lines",
    min: 0,
    max: 10_000,
};
pub const SCROLLBACK_LINES: IntRange = IntRange {
    key: "display.scrollback_lines",
    min: 100,
    max: 100_000,
};
pub const RAW_MAX_SIZE: IntRange = IntRange {
    key: "log.raw_max_size",
    min: 1,
    max: 1000,
};
pub const RAW_KEEP_DAYS: IntRange = IntRange {
    key: "log.raw_keep_days",
    min: 0,
    max: 3650,
};
pub const CHAT_MAX_SIZE: IntRange = IntRange {
    key: "log.chat_max_size",
    min: 1,
    max: 1000,
};
pub const CHAT_KEEP_DAYS: IntRange = IntRange {
    key: "log.chat_keep_days",
    min: 0,
    max: 36_500,
};
pub const CTCP_FLOOD_COUNT: IntRange = IntRange {
    key: "flood.ctcp_count",
    min: 1,
    max: 1000,
};
pub const CTCP_FLOOD_SECONDS: IntRange = IntRange {
    key: "flood.ctcp_seconds",
    min: 1,
    max: 3600,
};

impl SettingsFile {
    /// Problems worth telling the user about (out-of-range numbers).
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        REPLAY_LINES.check(self.display.replay_lines, &mut out);
        SCROLLBACK_LINES.check(self.display.scrollback_lines, &mut out);
        RAW_MAX_SIZE.check(self.log.raw_max_size, &mut out);
        RAW_KEEP_DAYS.check(self.log.raw_keep_days, &mut out);
        CHAT_MAX_SIZE.check(self.log.chat_max_size, &mut out);
        CHAT_KEEP_DAYS.check(self.log.chat_keep_days, &mut out);
        CTCP_FLOOD_COUNT.check(self.flood.ctcp_count, &mut out);
        CTCP_FLOOD_SECONDS.check(self.flood.ctcp_seconds, &mut out);
        out
    }
}

/// `[display]`: how and where lines are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct DisplaySettings {
    /// Where notices from users go (not those to a channel, or from the server).
    pub notice_target: NoticeTarget,
    /// Where replies to commands the user typed go (WHOIS, WHO, TIME, CTCP replies, …).
    pub reply_target: ReplyTarget,
    /// Where notices from the server go (e.g. an operator's server notices).
    pub server_notice_target: ServerNoticeTarget,
    /// Show who is typing (`+typing`) below the header.
    pub show_typing: bool,
    /// Join, part, quit and nick change lines: shown, collapsed or hidden.
    pub joinpart: JoinPartMode,
    /// Lines restored from history when a channel or query buffer opens.
    pub replay_lines: u32,
    /// Lines kept per buffer; older ones are dropped.
    pub scrollback_lines: u32,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            notice_target: NoticeTarget::default(),
            reply_target: ReplyTarget::default(),
            server_notice_target: ServerNoticeTarget::default(),
            show_typing: true,
            joinpart: JoinPartMode::default(),
            replay_lines: 1000,
            scrollback_lines: 10_000,
        }
    }
}

impl DisplaySettings {
    /// `scrollback_lines`, within its range.
    pub fn scrollback(&self) -> usize {
        SCROLLBACK_LINES.clamp(self.scrollback_lines) as usize
    }

    /// `replay_lines`, within its range and never more than the scrollback.
    pub fn replay(&self) -> usize {
        (REPLAY_LINES.clamp(self.replay_lines) as usize).min(self.scrollback())
    }
}

/// `[log]`: chat logs, the history used for replay, and the raw log
/// (`docs/client/features/logging.md`). Each network can turn all of it off
/// (`log = false` in `networks.toml`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LogSettings {
    /// Write chat logs and history for channels.
    pub enabled: bool,
    /// Also for queries.
    pub queries: bool,
    /// Rotate a chat log at this size (MB).
    pub chat_max_size: u32,
    /// Delete chat log parts and history older than this (days); 0 keeps
    /// everything.
    pub chat_keep_days: u32,
    /// Write the raw protocol log.
    pub raw: bool,
    /// Rotate the raw log at this size (MB).
    pub raw_max_size: u32,
    /// Delete rotated raw logs older than this (days); 0 keeps them.
    pub raw_keep_days: u32,
}

impl Default for LogSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            queries: true,
            chat_max_size: 10,
            chat_keep_days: 0,
            raw: true,
            raw_max_size: 10,
            raw_keep_days: 30,
        }
    }
}

/// `display.notice_target`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoticeTarget {
    /// The sender's query if open, else a channel shared with them, else the
    /// current buffer (`docs/client/features/buffers.md#notices`).
    #[default]
    Smart,
    /// The current buffer, if it is on the same network.
    Current,
    /// The server buffer.
    Server,
}

/// `display.reply_target`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplyTarget {
    /// The buffer the command was typed in.
    #[default]
    Current,
    /// The server buffer.
    Server,
}

/// `display.server_notice_target`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerNoticeTarget {
    /// The network's server buffer.
    #[default]
    Server,
    /// A "Server notices" buffer of their own, per network.
    Dedicated,
}

impl ServerNoticeTarget {
    pub const ALL: [Self; 2] = [Self::Server, Self::Dedicated];

    pub fn name(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Dedicated => "dedicated",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }
}

impl NoticeTarget {
    pub const ALL: [Self; 3] = [Self::Smart, Self::Current, Self::Server];

    pub fn name(self) -> &'static str {
        match self {
            Self::Smart => "smart",
            Self::Current => "current",
            Self::Server => "server",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// `display.joinpart`: how join, part, quit and nick change lines appear
/// (`docs/client/features/message-display.md#join-part-and-quit-messages`).
/// Networks (`networks.toml`) and channels (`channels.toml`) can override it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JoinPartMode {
    /// Every line.
    Show,
    /// Runs of them as one summary line that can be expanded.
    #[default]
    Collapse,
    /// None of them.
    Hide,
}

impl JoinPartMode {
    pub const ALL: [Self; 3] = [Self::Show, Self::Collapse, Self::Hide];

    pub fn name(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Collapse => "collapse",
            Self::Hide => "hide",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }
}

impl ReplyTarget {
    pub const ALL: [Self; 2] = [Self::Current, Self::Server];

    pub fn name(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Server => "server",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// A new `settings.toml`.
pub fn settings_template() -> String {
    format!(
        "# sanirc settings. Only values that differ from the defaults are stored here;\n\
         # the Settings window (Ctrl+,) writes this file and keeps your comments.\n\
         version = {SETTINGS_VERSION}\n"
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn defaults_and_values() {
        let s: SettingsFile = crate::parse("", Path::new("s")).unwrap().value;
        assert_eq!(s, SettingsFile::default());
        assert_eq!(s.display.notice_target, NoticeTarget::Smart);
        assert_eq!(s.display.reply_target, ReplyTarget::Current);
        assert_eq!(s.display.joinpart, JoinPartMode::Collapse);

        let text = "[display]\nnotice_target = \"server\"\nreply_target = \"server\"\n\
                    joinpart = \"hide\"\n";
        let s: SettingsFile = crate::parse(text, Path::new("s")).unwrap().value;
        assert_eq!(s.display.notice_target, NoticeTarget::Server);
        assert_eq!(s.display.reply_target, ReplyTarget::Server);
        assert_eq!(s.display.joinpart, JoinPartMode::Hide);
    }

    #[test]
    fn numbers_are_validated_and_clamped() {
        let text =
            "[display]\nreplay_lines = 50000\nscrollback_lines = 500\n\n[log]\nraw = false\n";
        let s: SettingsFile = crate::parse(text, Path::new("s")).unwrap().value;
        assert!(!s.log.raw);
        assert!(s.log.enabled, "default kept");
        let warnings = s.validate();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("display.replay_lines"));
        assert_eq!(s.display.scrollback(), 500);
        assert_eq!(s.display.replay(), 500, "never more than the scrollback");
    }

    #[test]
    fn invalid_values_are_errors() {
        let text = "[display]\nnotice_target = \"elsewhere\"\n";
        let e = crate::parse::<SettingsFile>(text, Path::new("s")).unwrap_err();
        assert!(e.message.contains("elsewhere"), "{e}");
    }

    #[test]
    fn names_round_trip() {
        for t in NoticeTarget::ALL {
            assert_eq!(NoticeTarget::from_name(t.name()), Some(t));
        }
        for t in ReplyTarget::ALL {
            assert_eq!(ReplyTarget::from_name(t.name()), Some(t));
        }
        for t in JoinPartMode::ALL {
            assert_eq!(JoinPartMode::from_name(t.name()), Some(t));
        }
        let s: SettingsFile = crate::parse(&settings_template(), Path::new("s"))
            .unwrap()
            .value;
        assert_eq!(s, SettingsFile::default());
    }
}
