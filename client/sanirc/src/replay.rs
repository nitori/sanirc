//! Replaying history: the raw lines stored for a channel or query
//! (`sanirc_log::History`) become buffer lines again, built the same way as
//! live ones. Also used to turn a line about to be stored into its chat log
//! text. GPUI-free.

use jiff::Timestamp;
use sanirc_client::proto::mode::parse_channel_modes;
use sanirc_client::proto::{Message, Source, ctcp};
use sanirc_log::HistoryRow;
use sanirc_text::{Templates, TextEvent};

use crate::buffer::{Line, LineKind};
use crate::network::Network;
use crate::theme;

/// The text event of a stored line, as the router would have produced it.
/// `own`: our nick when the line was stored. `None` for lines that aren't
/// part of a conversation.
pub fn text_event(msg: &Message, own: &[u8], net: &Network) -> Option<TextEvent> {
    let d = |b: &[u8]| net.decode(b);
    let source = msg.source.as_ref();
    let nick_bytes = source.map(Source::nick).unwrap_or_default();
    let nick = d(nick_bytes);
    let is_self = |n: &[u8]| net.same_name(n, own);
    let host = |s: Option<&Source>| match s.and_then(|s| Some((s.user()?, s.host()?))) {
        Some((u, h)) => format!("{}@{}", d(u), d(h)),
        None => "unknown host".into(),
    };
    let p = |i: usize| msg.param(i).unwrap_or_default();
    let cmd = &msg.command;

    if cmd.is("PRIVMSG") || cmd.is("NOTICE") {
        if source.is_none_or(Source::is_server) || nick.is_empty() {
            return None;
        }
        let st = net.conn.state();
        let target = p(0);
        let status_len = target
            .iter()
            .take_while(|b| st.isupport.statusmsg().contains(b))
            .count();
        let is_channel = st.isupport.is_channel(&target[status_len..]);
        let from_self = is_self(nick_bytes);
        let raw_text = p(1);
        if cmd.is("NOTICE") {
            if ctcp::parse(raw_text).is_some() {
                return None;
            }
            let text = d(raw_text);
            return Some(if from_self {
                TextEvent::NoticeSent {
                    target: d(target),
                    text,
                }
            } else {
                TextEvent::Notice { nick, text }
            });
        }
        return Some(match ctcp::parse(raw_text) {
            Some(c) if c.is("ACTION") => {
                let text = d(c.params);
                if from_self {
                    TextEvent::YourAction { nick, text }
                } else if is_channel {
                    TextEvent::ChannelAction { nick, text }
                } else {
                    TextEvent::PrivateAction { nick, text }
                }
            }
            Some(_) => return None,
            None => {
                let text = d(raw_text);
                if from_self {
                    TextEvent::YourMessage { nick, text }
                } else if is_channel {
                    TextEvent::ChannelMessage { nick, text }
                } else {
                    TextEvent::PrivateMessage { nick, text }
                }
            }
        });
    }
    if cmd.is("JOIN") {
        let (channel, host) = (d(p(0)), host(source));
        return Some(if is_self(nick_bytes) {
            TextEvent::YouJoin {
                nick,
                channel,
                host,
            }
        } else {
            TextEvent::Join {
                nick,
                channel,
                host,
            }
        });
    }
    if cmd.is("PART") {
        return Some(TextEvent::Part {
            nick,
            host: host(source),
            channel: d(p(0)),
            reason: Some(d(p(1))).filter(|r| !r.is_empty()),
        });
    }
    if cmd.is("KICK") {
        let kicker = if nick.is_empty() || source.is_some_and(Source::is_server) {
            "server".to_string()
        } else {
            nick
        };
        let (target, channel, reason) = (d(p(1)), d(p(0)), d(p(2)));
        return Some(if is_self(p(1)) {
            TextEvent::YouKicked {
                kicker,
                target,
                channel,
                reason,
            }
        } else {
            TextEvent::Kick {
                kicker,
                target,
                channel,
                reason,
            }
        });
    }
    if cmd.is("QUIT") {
        return Some(TextEvent::Quit {
            nick,
            reason: d(p(0)),
            host: host(source),
        });
    }
    if cmd.is("NICK") {
        let new = d(p(0));
        return Some(if is_self(nick_bytes) {
            TextEvent::YourNickChange { old: nick, new }
        } else {
            TextEvent::NickChange { old: nick, new }
        });
    }
    if cmd.is("TOPIC") {
        return Some(TextEvent::TopicChange {
            nick,
            topic: d(p(1)),
            channel: d(p(0)),
        });
    }
    if cmd.is("MODE") {
        let st = net.conn.state();
        let changes = parse_channel_modes(
            p(1),
            msg.params.get(2..).unwrap_or_default(),
            st.isupport.chanmodes(),
            st.isupport.prefix(),
        );
        let modes: Vec<String> = changes
            .iter()
            .map(|c| {
                let sign = if c.set { '+' } else { '-' };
                let arg = c
                    .arg
                    .as_deref()
                    .map(|a| format!(" {}", d(a)))
                    .unwrap_or_default();
                format!("{sign}{}{arg}", c.mode as char)
            })
            .collect();
        return Some(TextEvent::Mode {
            setter: source.filter(|s| !s.is_server()).map(|s| d(s.nick())),
            modes: modes.join(" "),
            target: d(p(0)),
        });
    }
    None
}

/// The buffer line for a stored history row, or `None` if it can't be read.
pub fn line(templates: &Templates, net: &Network, row: &HistoryRow) -> Option<Line> {
    let msg = Message::parse(&row.raw).ok()?;
    let event = text_event(&msg, &row.own_nick, net)?;
    let line = Line::from_event(templates, event);
    // The same colouring as live lines (see `router`).
    let nick = msg.source.as_ref().map(Source::nick).unwrap_or_default();
    let line = if line.kind == LineKind::Action || msg.command.is("JOIN") {
        line.colored(theme::nick_color(nick))
    } else {
        line
    };
    let time = Timestamp::from_millisecond(row.time_ms).ok();
    Some(line.at(time).highlighted(row.highlight))
}
