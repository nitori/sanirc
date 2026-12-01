//! Text events: every line printed for something that happened on IRC is a
//! typed [`TextEvent`], formatted by a template into the left column and body
//! (`docs/client/features/text-events.md`). Keeping the event lets a line be
//! re-rendered with other templates and gives plugins structured data.
//!
//! Only the events the client prints so far are here; the catalogue in the
//! docs grows into this enum.

use std::collections::HashMap;

use crate::RichText;
use crate::template::{self, Arg};

/// How a line is drawn (text colour, copy format).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    Message,
    Action,
    Notice,
    Event,
    Error,
    Raw,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextEvent {
    // Messages.
    ChannelMessage {
        nick: String,
        text: String,
    },
    YourMessage {
        nick: String,
        text: String,
    },
    PrivateMessage {
        nick: String,
        text: String,
    },
    ChannelAction {
        nick: String,
        text: String,
    },
    YourAction {
        nick: String,
        text: String,
    },
    PrivateAction {
        nick: String,
        text: String,
    },
    Notice {
        nick: String,
        text: String,
    },
    NoticeSent {
        target: String,
        text: String,
    },
    ServerNotice {
        text: String,
        server: String,
    },
    CtcpRequest {
        nick: String,
        command: String,
        args: String,
    },
    CtcpReply {
        nick: String,
        command: String,
        args: String,
    },
    CtcpSent {
        target: String,
        command: String,
        args: String,
    },
    /// A reply to our `/ping`, with the round trip in seconds.
    CtcpPingReply {
        nick: String,
        seconds: String,
    },
    // Channel membership and state.
    YouJoin {
        nick: String,
        channel: String,
        host: String,
    },
    Join {
        nick: String,
        channel: String,
        host: String,
    },
    Part {
        nick: String,
        host: String,
        channel: String,
        reason: Option<String>,
    },
    Kick {
        kicker: String,
        target: String,
        channel: String,
        reason: String,
    },
    YouKicked {
        kicker: String,
        target: String,
        channel: String,
        reason: String,
    },
    Quit {
        nick: String,
        reason: String,
        host: String,
    },
    NickChange {
        old: String,
        new: String,
    },
    YourNickChange {
        old: String,
        new: String,
    },
    Topic {
        channel: String,
        topic: String,
    },
    TopicChange {
        nick: String,
        topic: String,
        channel: String,
    },
    TopicSetBy {
        channel: String,
        setter: String,
        time: String,
    },
    /// `setter` is `None` for modes set by the server.
    Mode {
        setter: Option<String>,
        modes: String,
        target: String,
    },
    /// Our own user modes, all of them (`+ix`, or "none"): after a change,
    /// or asked for (`221`).
    UserModes {
        modes: String,
    },
    // Server output.
    ServerText {
        text: String,
    },
    ServerError {
        text: String,
    },
    Disconnected {
        reason: String,
    },
    /// The server requires TLS (STS); reconnecting securely.
    StsUpgrade {
        host: String,
        port: String,
    },
    // IRCv3.
    RealnameChange {
        nick: String,
        realname: String,
    },
    InviteReceived {
        nick: String,
        channel: String,
    },
    InvitedOther {
        nick: String,
        target: String,
        channel: String,
    },
    // Notify list.
    NotifyOnline {
        nick: String,
        host: String,
        network: String,
    },
    NotifyOffline {
        nick: String,
        network: String,
    },
    // Raw protocol log.
    RawIn {
        line: String,
    },
    RawOut {
        line: String,
    },
}

/// The kind of a [`TextEvent`]: what templates are keyed by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    ChannelMessage,
    YourMessage,
    PrivateMessage,
    ChannelAction,
    YourAction,
    PrivateAction,
    Notice,
    NoticeSent,
    ServerNotice,
    CtcpRequest,
    CtcpReply,
    CtcpSent,
    CtcpPingReply,
    YouJoin,
    Join,
    Part,
    PartWithReason,
    Kick,
    YouKicked,
    Quit,
    NickChange,
    YourNickChange,
    Topic,
    TopicChange,
    TopicSetBy,
    Mode,
    UserModes,
    ServerText,
    ServerError,
    Disconnected,
    StsUpgrade,
    RealnameChange,
    InviteReceived,
    InvitedOther,
    NotifyOnline,
    NotifyOffline,
    RawIn,
    RawOut,
}

impl EventKind {
    pub const ALL: &[EventKind] = &[
        Self::ChannelMessage,
        Self::YourMessage,
        Self::PrivateMessage,
        Self::ChannelAction,
        Self::YourAction,
        Self::PrivateAction,
        Self::Notice,
        Self::NoticeSent,
        Self::ServerNotice,
        Self::CtcpRequest,
        Self::CtcpReply,
        Self::CtcpSent,
        Self::CtcpPingReply,
        Self::YouJoin,
        Self::Join,
        Self::Part,
        Self::PartWithReason,
        Self::Kick,
        Self::YouKicked,
        Self::Quit,
        Self::NickChange,
        Self::YourNickChange,
        Self::Topic,
        Self::TopicChange,
        Self::TopicSetBy,
        Self::Mode,
        Self::UserModes,
        Self::ServerText,
        Self::ServerError,
        Self::Disconnected,
        Self::StsUpgrade,
        Self::RealnameChange,
        Self::InviteReceived,
        Self::InvitedOther,
        Self::NotifyOnline,
        Self::NotifyOffline,
        Self::RawIn,
        Self::RawOut,
    ];

    /// Shown in the template editor; also the key in a template file.
    pub fn name(self) -> &'static str {
        match self {
            Self::ChannelMessage => "Channel message",
            Self::YourMessage => "Your message",
            Self::PrivateMessage => "Private message",
            Self::ChannelAction => "Channel action",
            Self::YourAction => "Your action",
            Self::PrivateAction => "Private action",
            Self::Notice => "Notice received",
            Self::NoticeSent => "Notice sent",
            Self::ServerNotice => "Server notice",
            Self::CtcpRequest => "CTCP request",
            Self::CtcpReply => "CTCP reply",
            Self::CtcpSent => "CTCP sent",
            Self::CtcpPingReply => "Ping reply",
            Self::YouJoin => "You join",
            Self::Join => "Join",
            Self::Part => "Part",
            Self::PartWithReason => "Part with reason",
            Self::Kick => "Kick",
            Self::YouKicked => "You kicked",
            Self::Quit => "Quit",
            Self::NickChange => "Nick change",
            Self::YourNickChange => "Your nick change",
            Self::Topic => "Topic",
            Self::TopicChange => "Topic change",
            Self::TopicSetBy => "Topic set by",
            Self::Mode => "Mode change",
            Self::UserModes => "Own user modes",
            Self::ServerText => "Server text",
            Self::ServerError => "Server error",
            Self::Disconnected => "Disconnected",
            Self::StsUpgrade => "STS upgrade",
            Self::RealnameChange => "Real name change",
            Self::InviteReceived => "Invite received",
            Self::InvitedOther => "Invited other",
            Self::NotifyOnline => "Notify online",
            Self::NotifyOffline => "Notify offline",
            Self::RawIn => "Raw line received",
            Self::RawOut => "Raw line sent",
        }
    }

    /// Argument names, in order (`$1`, `$2`, …).
    pub fn arg_names(self) -> &'static [&'static str] {
        match self {
            Self::ChannelMessage
            | Self::YourMessage
            | Self::PrivateMessage
            | Self::ChannelAction
            | Self::YourAction
            | Self::PrivateAction
            | Self::Notice => &["nick", "text"],
            Self::NoticeSent => &["target", "text"],
            Self::ServerNotice => &["text", "server"],
            Self::CtcpRequest | Self::CtcpReply => &["nick", "command", "arguments"],
            Self::CtcpSent => &["target", "command", "arguments"],
            Self::CtcpPingReply => &["nick", "seconds"],
            Self::YouJoin | Self::Join => &["nick", "channel", "host"],
            Self::Part => &["nick", "host", "channel"],
            Self::PartWithReason => &["nick", "host", "channel", "reason"],
            Self::Kick | Self::YouKicked => &["kicker", "target", "channel", "reason"],
            Self::Quit => &["nick", "reason", "host"],
            Self::NickChange | Self::YourNickChange => &["old nick", "new nick"],
            Self::Topic => &["channel", "topic"],
            Self::TopicChange => &["nick", "topic", "channel"],
            Self::TopicSetBy => &["channel", "setter", "time"],
            Self::Mode => &["setter", "modes", "target"],
            Self::UserModes => &["modes"],
            Self::ServerText | Self::ServerError | Self::Disconnected => &["text"],
            Self::StsUpgrade => &["host", "port"],
            Self::RealnameChange => &["nick", "real name"],
            Self::InviteReceived => &["nick", "channel"],
            Self::InvitedOther => &["inviter", "invitee", "channel"],
            Self::NotifyOnline => &["nick", "host", "network"],
            Self::NotifyOffline => &["nick", "network"],
            Self::RawIn | Self::RawOut => &["line"],
        }
    }

    pub fn default_template(self) -> &'static str {
        match self {
            Self::ChannelMessage | Self::YourMessage | Self::PrivateMessage => "$1$t$2",
            Self::ChannelAction | Self::YourAction | Self::PrivateAction => "*$t$1 $2",
            Self::Notice => "-$1-$t$2",
            Self::NoticeSent => "->$1<-$t$2",
            Self::ServerNotice => "-$2-$t$1",
            Self::CtcpRequest => "*$tCTCP $2 from $1 $3",
            Self::CtcpReply => "*$tCTCP $2 reply from $1: $3",
            Self::CtcpSent => ">$1<$tCTCP $2 $3",
            Self::CtcpPingReply => "*$tPing reply from $1: $2 s",
            Self::YouJoin => "-->$tYou have joined $2",
            Self::Join => "-->$t$1 ($3) has joined $2",
            Self::Part => "<--$t$1 ($2) has left $3",
            Self::PartWithReason => "<--$t$1 ($2) has left $3 ($4)",
            Self::Kick => "<--$t$1 has kicked $2 from $3 ($4)",
            Self::YouKicked => "<--$t$1 has kicked you from $3 ($4)",
            Self::Quit => "<--$t$1 ($3) has quit ($2)",
            Self::NickChange => "*$t$1 is now known as $2",
            Self::YourNickChange => "*$tYou are now known as $2",
            Self::Topic => "*$tTopic for $1: $2",
            Self::TopicChange => "*$t$1 changed the topic to: $2",
            Self::TopicSetBy => "*$tTopic set by $2 on $3",
            Self::Mode => "*$t$1 sets mode $2 on $3",
            Self::UserModes => "*$tYour user modes: $1",
            Self::ServerText => "-$t$1",
            Self::ServerError => "!$t$1",
            Self::Disconnected => "!$tDisconnected: $1",
            Self::StsUpgrade => {
                "*$t$1 requires a secure connection (STS), reconnecting with TLS on port $2"
            }
            Self::RealnameChange => "*$t$1's real name is now: $2",
            Self::InviteReceived => "*$t$1 invites you to $2",
            Self::InvitedOther => "*$t$1 invited $2 into $3",
            Self::NotifyOnline => "*$t$1 ($2) is online on $3",
            Self::NotifyOffline => "*$t$1 is offline on $2",
            Self::RawIn => "<<$t$1",
            Self::RawOut => ">>$t$1",
        }
    }

    pub fn line_kind(self) -> LineKind {
        match self {
            Self::ChannelMessage | Self::YourMessage | Self::PrivateMessage => LineKind::Message,
            Self::ChannelAction | Self::YourAction | Self::PrivateAction => LineKind::Action,
            Self::Notice | Self::NoticeSent | Self::ServerNotice => LineKind::Notice,
            Self::ServerError | Self::Disconnected => LineKind::Error,
            Self::RawIn | Self::RawOut => LineKind::Raw,
            _ => LineKind::Event,
        }
    }
}

impl TextEvent {
    pub fn kind(&self) -> EventKind {
        match self {
            Self::ChannelMessage { .. } => EventKind::ChannelMessage,
            Self::YourMessage { .. } => EventKind::YourMessage,
            Self::PrivateMessage { .. } => EventKind::PrivateMessage,
            Self::ChannelAction { .. } => EventKind::ChannelAction,
            Self::YourAction { .. } => EventKind::YourAction,
            Self::PrivateAction { .. } => EventKind::PrivateAction,
            Self::Notice { .. } => EventKind::Notice,
            Self::NoticeSent { .. } => EventKind::NoticeSent,
            Self::ServerNotice { .. } => EventKind::ServerNotice,
            Self::CtcpRequest { .. } => EventKind::CtcpRequest,
            Self::CtcpReply { .. } => EventKind::CtcpReply,
            Self::CtcpSent { .. } => EventKind::CtcpSent,
            Self::CtcpPingReply { .. } => EventKind::CtcpPingReply,
            Self::YouJoin { .. } => EventKind::YouJoin,
            Self::Join { .. } => EventKind::Join,
            Self::Part { reason: None, .. } => EventKind::Part,
            Self::Part {
                reason: Some(_), ..
            } => EventKind::PartWithReason,
            Self::Kick { .. } => EventKind::Kick,
            Self::YouKicked { .. } => EventKind::YouKicked,
            Self::Quit { .. } => EventKind::Quit,
            Self::NickChange { .. } => EventKind::NickChange,
            Self::YourNickChange { .. } => EventKind::YourNickChange,
            Self::Topic { .. } => EventKind::Topic,
            Self::TopicChange { .. } => EventKind::TopicChange,
            Self::TopicSetBy { .. } => EventKind::TopicSetBy,
            Self::Mode { .. } => EventKind::Mode,
            Self::UserModes { .. } => EventKind::UserModes,
            Self::ServerText { .. } => EventKind::ServerText,
            Self::ServerError { .. } => EventKind::ServerError,
            Self::Disconnected { .. } => EventKind::Disconnected,
            Self::StsUpgrade { .. } => EventKind::StsUpgrade,
            Self::RealnameChange { .. } => EventKind::RealnameChange,
            Self::InviteReceived { .. } => EventKind::InviteReceived,
            Self::InvitedOther { .. } => EventKind::InvitedOther,
            Self::NotifyOnline { .. } => EventKind::NotifyOnline,
            Self::NotifyOffline { .. } => EventKind::NotifyOffline,
            Self::RawIn { .. } => EventKind::RawIn,
            Self::RawOut { .. } => EventKind::RawOut,
        }
    }

    /// Template arguments, in the order of [`EventKind::arg_names`].
    pub fn args(&self) -> Vec<Arg> {
        let nick = |s: &str| Arg::Nick(s.to_string());
        let chan = |s: &str| Arg::Channel(s.to_string());
        let text = |s: &str| Arg::Text(s.to_string());
        let plain = |s: &str| Arg::Plain(s.to_string());
        match self {
            Self::ChannelMessage { nick: n, text: t }
            | Self::YourMessage { nick: n, text: t }
            | Self::PrivateMessage { nick: n, text: t }
            | Self::ChannelAction { nick: n, text: t }
            | Self::YourAction { nick: n, text: t }
            | Self::PrivateAction { nick: n, text: t }
            | Self::Notice { nick: n, text: t } => vec![nick(n), text(t)],
            Self::NoticeSent { target, text: t } => vec![nick(target), text(t)],
            Self::ServerNotice { text: t, server } => vec![text(t), plain(server)],
            Self::CtcpRequest {
                nick: n,
                command,
                args,
            }
            | Self::CtcpReply {
                nick: n,
                command,
                args,
            } => vec![nick(n), plain(command), text(args)],
            Self::CtcpSent {
                target,
                command,
                args,
            } => vec![nick(target), plain(command), text(args)],
            Self::CtcpPingReply { nick: n, seconds } => vec![nick(n), plain(seconds)],
            Self::YouJoin {
                nick: n,
                channel,
                host,
            }
            | Self::Join {
                nick: n,
                channel,
                host,
            } => vec![nick(n), chan(channel), plain(host)],
            Self::Part {
                nick: n,
                host,
                channel,
                reason,
            } => {
                let mut v = vec![nick(n), plain(host), chan(channel)];
                v.extend(reason.as_deref().map(text));
                v
            }
            Self::Kick {
                kicker,
                target,
                channel,
                reason,
            }
            | Self::YouKicked {
                kicker,
                target,
                channel,
                reason,
            } => vec![nick(kicker), nick(target), chan(channel), text(reason)],
            Self::Quit {
                nick: n,
                reason,
                host,
            } => vec![nick(n), text(reason), plain(host)],
            Self::NickChange { old, new } | Self::YourNickChange { old, new } => {
                vec![nick(old), nick(new)]
            }
            Self::Topic { channel, topic } => vec![chan(channel), text(topic)],
            Self::TopicChange {
                nick: n,
                topic,
                channel,
            } => vec![nick(n), text(topic), chan(channel)],
            Self::TopicSetBy {
                channel,
                setter,
                time,
            } => vec![chan(channel), nick(setter), plain(time)],
            Self::Mode {
                setter,
                modes,
                target,
            } => vec![
                match setter {
                    Some(s) => nick(s),
                    None => plain("The server"),
                },
                plain(modes),
                plain(target),
            ],
            Self::UserModes { modes } => vec![plain(modes)],
            Self::ServerText { text: t } | Self::ServerError { text: t } => vec![text(t)],
            Self::Disconnected { reason } => vec![plain(reason)],
            Self::StsUpgrade { host, port } => vec![plain(host), plain(port)],
            Self::RealnameChange { nick: n, realname } => vec![nick(n), text(realname)],
            Self::InviteReceived { nick: n, channel } => vec![nick(n), chan(channel)],
            Self::InvitedOther {
                nick: n,
                target,
                channel,
            } => vec![nick(n), nick(target), chan(channel)],
            Self::NotifyOnline {
                nick: n,
                host,
                network,
            } => vec![nick(n), plain(host), plain(network)],
            Self::NotifyOffline { nick: n, network } => vec![nick(n), plain(network)],
            // Protocol lines are shown verbatim, never parsed for formatting.
            Self::RawIn { line } | Self::RawOut { line } => vec![plain(line)],
        }
    }
}

/// Templates per event kind: the defaults plus the user's overrides.
#[derive(Clone, Debug, Default)]
pub struct Templates {
    overrides: HashMap<EventKind, String>,
}

impl Templates {
    pub fn template(&self, kind: EventKind) -> &str {
        self.overrides
            .get(&kind)
            .map(String::as_str)
            .unwrap_or_else(|| kind.default_template())
    }

    /// Replace the template for `kind`, after checking its arguments.
    pub fn set(&mut self, kind: EventKind, template: impl Into<String>) -> Result<(), String> {
        let template = template.into();
        template::validate(&template, kind.arg_names().len())?;
        self.overrides.insert(kind, template);
        Ok(())
    }

    pub fn reset(&mut self, kind: EventKind) {
        self.overrides.remove(&kind);
    }

    /// The left column and body for `event`.
    pub fn render(&self, event: &TextEvent) -> (RichText, RichText) {
        template::render(self.template(event.kind()), &event.args())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_templates_are_valid() {
        for &kind in EventKind::ALL {
            template::validate(kind.default_template(), kind.arg_names().len())
                .unwrap_or_else(|e| panic!("{}: {e}", kind.name()));
        }
    }

    #[test]
    fn args_match_arg_names() {
        let samples = [
            TextEvent::ChannelMessage {
                nick: "a".into(),
                text: "b".into(),
            },
            TextEvent::Part {
                nick: "a".into(),
                host: "h".into(),
                channel: "#c".into(),
                reason: Some("r".into()),
            },
            TextEvent::Part {
                nick: "a".into(),
                host: "h".into(),
                channel: "#c".into(),
                reason: None,
            },
            TextEvent::Mode {
                setter: None,
                modes: "+o x".into(),
                target: "#c".into(),
            },
            TextEvent::UserModes {
                modes: "+ix".into(),
            },
            TextEvent::RawIn {
                line: "PING".into(),
            },
        ];
        for e in samples {
            assert_eq!(e.args().len(), e.kind().arg_names().len(), "{e:?}");
        }
    }

    #[test]
    fn render_with_defaults_and_overrides() {
        let mut t = Templates::default();
        let quit = TextEvent::Quit {
            nick: "erin".into(),
            reason: "Ping timeout".into(),
            host: "erin@203.0.113.7".into(),
        };
        let (left, body) = t.render(&quit);
        assert_eq!(left.text(), "<--");
        assert_eq!(
            body.text(),
            "erin (erin@203.0.113.7) has quit (Ping timeout)"
        );
        assert_eq!(body.first_nick(), Some("erin"));

        t.set(EventKind::Quit, "%B$1%B left: $2").unwrap();
        let (left, body) = t.render(&quit);
        assert!(left.is_empty());
        assert_eq!(body.text(), "erin left: Ping timeout");
        assert!(t.set(EventKind::Quit, "$4").is_err());
        t.reset(EventKind::Quit);
        assert_eq!(
            t.template(EventKind::Quit),
            EventKind::Quit.default_template()
        );
    }

    #[test]
    fn raw_lines_are_verbatim() {
        let (_, body) = Templates::default().render(&TextEvent::RawOut {
            line: "PRIVMSG #a :\x02not bold".into(),
        });
        assert_eq!(body.text(), "PRIVMSG #a :\x02not bold");
    }
}
