//! Routing of connection events: for each [`Event`], which buffer it goes to,
//! which line it becomes, what activity it raises and how the [`Network`]
//! changes. No GPUI context here; the workspace carries out the [`Action`]s.

use gpui::Hsla;
use sanirc_client::proto::formatting;
use sanirc_client::proto::{Command, Message};
use sanirc_client::{Event, MessageEvent, MessageKind};
use sanirc_text::{Templates, TextEvent};

use crate::buffer::{Activity, BufferKind, Line, LineKind};
use crate::network::{Network, RAW_TARGET};
use crate::theme;

/// What the workspace must do for one event, in order.
#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "almost every action is a Push, and the list lives for one event"
)]
pub enum Action {
    /// Append a line to `buffer` (an index into `net.buffers`).
    Push {
        buffer: usize,
        line: Line,
        level: Activity,
    },
    /// Select this buffer: a channel the user asked to join was joined.
    Select(usize),
    /// A query buffer followed a nick change; a selection of `old` must follow too.
    Renamed { old: Vec<u8>, new: Vec<u8> },
    /// The connection dropped without being asked to; reconnect later.
    Reconnect,
    /// Connect again right away (after an STS upgrade).
    ConnectNow,
    /// Store or refresh (zero `duration`: remove) the STS policy of `host`.
    StsPolicy {
        host: String,
        port: u16,
        duration: u64,
    },
    /// Restart the expiry of `host`'s STS policy: its connection closed.
    StsReschedule { host: String },
}

/// Route one event of `net`. `current`: the selected buffer, if it belongs to
/// this network; replies and errors without a better place go there.
pub fn route(
    net: &mut Network,
    templates: &Templates,
    current: Option<usize>,
    ev: Event,
) -> Vec<Action> {
    let mut r = Router {
        net,
        templates,
        current,
        actions: Vec::new(),
    };
    r.event(ev);
    r.actions
}

struct Router<'a> {
    net: &'a mut Network,
    templates: &'a Templates,
    current: Option<usize>,
    actions: Vec<Action>,
}

impl Router<'_> {
    fn d(&self, bytes: &[u8]) -> String {
        self.net.decode(bytes)
    }

    fn line(&self, event: TextEvent) -> Line {
        Line::from_event(self.templates, event)
    }

    fn push(&mut self, buffer: usize, line: Line, level: Activity) {
        self.actions.push(Action::Push {
            buffer,
            line,
            level,
        });
    }

    /// The selected buffer if it belongs to this network, else the server buffer.
    fn current_or_server(&self) -> usize {
        self.current.unwrap_or(0)
    }

    /// `user@host` of a source, for join/part/quit lines.
    fn host(&self, source: &sanirc_client::proto::Source) -> String {
        match (source.user(), source.host()) {
            (Some(u), Some(h)) => format!("{}@{}", self.d(u), self.d(h)),
            _ => "unknown host".into(),
        }
    }

    fn event(&mut self, ev: Event) {
        match ev {
            Event::RawIn(bytes) => self.raw_line(false, &bytes, theme::dim()),
            Event::RawOut(bytes) => self.raw_line(true, &bytes, theme::accent()),
            Event::Names { .. } | Event::SaslSucceeded => {}
            Event::Away { .. } | Event::Account { .. } | Event::HostChanged { .. } => {}
            Event::Registered { nick } => {
                let line = Line::event(format!("Registered as {}.", self.d(&nick)));
                self.net.registered = true;
                self.net.attempts = 0;
                self.push(0, line, Activity::Events);
            }
            Event::SaslFailed { reason } => {
                let required = self
                    .net
                    .spec
                    .client
                    .sasl
                    .as_ref()
                    .is_some_and(|s| s.required);
                let next = if required {
                    "Disconnecting (sasl_required)."
                } else {
                    "Continuing without authentication."
                };
                let line = Line::error(format!("SASL authentication failed: {reason}. {next}"));
                self.push(0, line, Activity::Highlight);
            }
            Event::Caps { enabled } => {
                let line = Line::event(format!("Capabilities: {}", enabled.join(" ")));
                self.push(0, line, Activity::None);
            }
            Event::Message(m) => self.message(m),
            Event::Joined {
                channel,
                source,
                is_self,
                ..
            } => {
                let host = self.host(&source);
                let (nick, chan) = (self.d(source.nick()), self.d(&channel));
                let event = if is_self {
                    TextEvent::YouJoin {
                        nick,
                        channel: chan,
                        host,
                    }
                } else {
                    TextEvent::Join {
                        nick,
                        channel: chan,
                        host,
                    }
                };
                let line = self.line(event).colored(theme::nick_color(source.nick()));
                let net = &mut *self.net;
                let bi = net.buffer_for(BufferKind::Channel, &channel);
                if is_self {
                    net.buffers[bi].joined = true;
                    let pos = net
                        .pending_focus
                        .iter()
                        .position(|c| net.conn.state().casemapping().eq(c, &channel));
                    if let Some(pos) = pos {
                        net.pending_focus.remove(pos);
                        self.actions.push(Action::Select(bi));
                    }
                }
                self.push(bi, line, Activity::Events);
            }
            Event::Parted {
                channel,
                source,
                reason,
                is_self,
            } => {
                let line = self.line(TextEvent::Part {
                    nick: self.d(source.nick()),
                    host: self.host(&source),
                    channel: self.d(&channel),
                    reason: reason.map(|r| self.d(&r)).filter(|r| !r.is_empty()),
                });
                if let Some(bi) = self.net.find(&channel) {
                    if is_self {
                        self.net.buffers[bi].joined = false;
                    }
                    self.push(bi, line, Activity::Events);
                }
            }
            Event::Kicked {
                channel,
                by,
                target,
                reason,
                is_self,
            } => {
                let kicker = by
                    .map(|s| self.d(s.nick()))
                    .unwrap_or_else(|| "server".into());
                let (target, channel_name) = (self.d(&target), self.d(&channel));
                let reason = reason.map(|r| self.d(&r)).unwrap_or_default();
                let line = self.line(if is_self {
                    TextEvent::YouKicked {
                        kicker,
                        target,
                        channel: channel_name,
                        reason,
                    }
                } else {
                    TextEvent::Kick {
                        kicker,
                        target,
                        channel: channel_name,
                        reason,
                    }
                });
                if let Some(bi) = self.net.find(&channel) {
                    if is_self {
                        self.net.buffers[bi].joined = false;
                    }
                    let level = if is_self {
                        Activity::Highlight
                    } else {
                        Activity::Events
                    };
                    self.push(bi, line, level);
                }
            }
            Event::Quit {
                source,
                reason,
                channels,
            } => {
                let line = self.line(TextEvent::Quit {
                    nick: self.d(source.nick()),
                    reason: reason.map(|r| self.d(&r)).unwrap_or_default(),
                    host: self.host(&source),
                });
                let mut targets: Vec<usize> =
                    channels.iter().filter_map(|c| self.net.find(c)).collect();
                targets.extend(self.net.find(source.nick()));
                for bi in targets {
                    self.push(bi, line.clone(), Activity::Events);
                }
            }
            Event::NickChanged {
                old,
                new,
                is_self,
                channels,
            } => {
                let (old_nick, new_nick) = (self.d(&old), self.d(&new));
                let line = self.line(if is_self {
                    TextEvent::YourNickChange {
                        old: old_nick,
                        new: new_nick,
                    }
                } else {
                    TextEvent::NickChange {
                        old: old_nick,
                        new: new_nick,
                    }
                });
                let mut targets: Vec<usize> =
                    channels.iter().filter_map(|c| self.net.find(c)).collect();
                if is_self {
                    targets.push(0);
                }
                // A query with the renamed user follows the new nick.
                if let Some(qi) = self.net.find(&old).filter(|&i| i > 0) {
                    let title = self.d(&new);
                    let buf = &mut self.net.buffers[qi];
                    if buf.kind == BufferKind::Query {
                        buf.target = new.clone();
                        buf.title = title.into();
                        self.actions.push(Action::Renamed {
                            old: old.clone(),
                            new: new.clone(),
                        });
                        targets.push(qi);
                    }
                }
                for bi in targets {
                    self.push(bi, line.clone(), Activity::Events);
                }
            }
            Event::Topic {
                channel,
                topic,
                by,
                changed,
            } => {
                let line = self.line(match (changed, by) {
                    (true, Some(by)) => TextEvent::TopicChange {
                        nick: self.d(&by),
                        topic: self.d(&topic),
                        channel: self.d(&channel),
                    },
                    _ => TextEvent::Topic {
                        channel: self.d(&channel),
                        topic: self.d(&topic),
                    },
                });
                let bi = self.net.buffer_for(BufferKind::Channel, &channel);
                self.push(bi, line, Activity::Events);
            }
            Event::TopicWhoTime {
                channel,
                setter,
                time,
            } => {
                let line = self.line(TextEvent::TopicSetBy {
                    channel: self.d(&channel),
                    setter: self.d(&setter),
                    time: time
                        .map(|t| {
                            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                                .strftime("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|| "an unknown date".into()),
                });
                if let Some(bi) = self.net.find(&channel) {
                    self.push(bi, line, Activity::None);
                }
            }
            Event::Mode {
                target,
                source,
                changes,
            } => {
                let setter = source.filter(|s| !s.is_server()).map(|s| self.d(s.nick()));
                let modes: Vec<String> = changes
                    .iter()
                    .map(|c| {
                        let sign = if c.set { '+' } else { '-' };
                        let arg = c
                            .arg
                            .as_deref()
                            .map(|a| format!(" {}", self.d(a)))
                            .unwrap_or_default();
                        format!("{sign}{}{arg}", c.mode as char)
                    })
                    .collect();
                let line = self.line(TextEvent::Mode {
                    setter,
                    modes: modes.join(" "),
                    target: self.d(&target),
                });
                let bi = if self.net.conn.state().isupport.is_channel(&target) {
                    self.net.find(&target)
                } else {
                    Some(0)
                };
                if let Some(bi) = bi {
                    self.push(bi, line, Activity::Events);
                }
            }
            Event::Lag(rtt) => self.net.lag = Some(rtt),
            Event::StsUpgrade { port } => {
                let host = self.net.host.clone();
                let line = self.line(TextEvent::StsUpgrade {
                    host: host.clone(),
                    port: port.to_string(),
                });
                self.net.sts_upgrade = Some((host, port));
                self.net.upgrading = true;
                self.push(0, line, Activity::Events);
            }
            Event::StsPolicy { duration } => {
                let host = self.net.host.clone();
                let secs = duration.as_secs();
                self.net.sts_seen = secs > 0;
                let text = if secs == 0 {
                    format!("{host} removed its STS policy.")
                } else {
                    format!(
                        "STS policy: {host} accepts only TLS connections for the next {}.",
                        human_duration(secs)
                    )
                };
                self.actions.push(Action::StsPolicy {
                    host,
                    port: self.net.port,
                    duration: secs,
                });
                self.push(0, Line::event(text), Activity::None);
            }
            Event::ServerText(msg) => self.server_text(msg),
            Event::Error(e) => {
                let bi = self.current_or_server();
                self.push(bi, Line::error(e), Activity::Highlight);
            }
            Event::Disconnected {
                reason,
                requested,
                channels,
            } => {
                let line = self.line(TextEvent::Disconnected { reason });
                let net = &mut *self.net;
                let was_registered = net.registered;
                if was_registered {
                    net.rejoin = channels;
                }
                net.registered = false;
                net.out = None;
                net.lag = None;
                for b in &mut net.buffers {
                    b.joined = false;
                }
                for bi in 0..self.net.buffers.len() {
                    self.push(bi, line.clone(), Activity::Events);
                }
                if std::mem::take(&mut self.net.sts_seen) {
                    let host = self.net.host.clone();
                    self.actions.push(Action::StsReschedule { host });
                }
                if std::mem::take(&mut self.net.upgrading) {
                    // Same server, now with TLS (see `network::enforce_sts`).
                    self.actions.push(Action::ConnectNow);
                } else if !requested {
                    // Failing before registration suggests trying another server.
                    if !was_registered {
                        self.net.next_server();
                    }
                    self.actions.push(Action::Reconnect);
                }
            }
        }
    }

    /// Append a protocol line to the raw log, if it is open. Control characters
    /// are shown as symbols instead of being interpreted as formatting.
    fn raw_line(&mut self, outgoing: bool, bytes: &[u8], color: Hsla) {
        let Some(bi) = self.net.find(RAW_TARGET) else {
            return;
        };
        let text: String = self
            .d(bytes)
            .chars()
            .map(|c| match c {
                '\x00'..='\x1f' => char::from_u32(0x2400 + c as u32).unwrap_or(c),
                '\x7f' => '\u{2421}',
                c => c,
            })
            .collect();
        let event = if outgoing {
            TextEvent::RawOut { line: text }
        } else {
            TextEvent::RawIn { line: text }
        };
        let line = self.line(event).colored(color);
        self.push(bi, line, Activity::None);
    }

    fn message(&mut self, m: MessageEvent) {
        let net = &*self.net;
        let st = net.conn.state();
        let nick_bytes = m
            .source
            .as_ref()
            .map(|s| s.nick().to_vec())
            .unwrap_or_default();
        let nick = net.decode(&nick_bytes);
        let text = net.decode(&m.text);
        let target_text = net.decode(&m.target);
        let own = net.decode(&st.nick);

        // `@#chan` (STATUSMSG) goes to `#chan`.
        let status_len = m
            .target
            .iter()
            .take_while(|b| st.isupport.statusmsg().contains(b))
            .count();
        let chan_target = &m.target[status_len..];
        let is_channel = st.isupport.is_channel(chan_target);
        let from_server = m.source.as_ref().is_none_or(|s| s.is_server()) || nick.is_empty();
        let registered = st.registered;

        let bi = if is_channel {
            self.net.buffer_for(BufferKind::Channel, chan_target)
        } else if m.from_self {
            self.net
                .find(&m.target)
                .unwrap_or_else(|| self.current_or_server())
        } else if from_server || !registered {
            0
        } else {
            match m.kind {
                MessageKind::Privmsg | MessageKind::Action => {
                    self.net.buffer_for(BufferKind::Query, &nick_bytes)
                }
                _ => self
                    .net
                    .find(&nick_bytes)
                    .unwrap_or_else(|| self.current_or_server()),
            }
        };

        let highlight = !m.from_self
            && match m.kind {
                MessageKind::Privmsg | MessageKind::Action | MessageKind::Notice => {
                    (!is_channel && !from_server) || mentions(&formatting::strip(&text), &own)
                }
                _ => false,
            };
        let color = theme::nick_color(&nick_bytes);
        let (event, level) = match &m.kind {
            MessageKind::Privmsg => (
                if m.from_self {
                    TextEvent::YourMessage { nick, text }
                } else if is_channel {
                    TextEvent::ChannelMessage { nick, text }
                } else {
                    TextEvent::PrivateMessage { nick, text }
                },
                Activity::Messages,
            ),
            MessageKind::Action => (
                if m.from_self {
                    TextEvent::YourAction { nick, text }
                } else if is_channel {
                    TextEvent::ChannelAction { nick, text }
                } else {
                    TextEvent::PrivateAction { nick, text }
                },
                Activity::Messages,
            ),
            MessageKind::Notice => (
                if m.from_self {
                    TextEvent::NoticeSent {
                        target: target_text,
                        text,
                    }
                } else if from_server {
                    TextEvent::ServerNotice {
                        text,
                        server: if nick.is_empty() {
                            "server".into()
                        } else {
                            nick
                        },
                    }
                } else {
                    TextEvent::Notice { nick, text }
                },
                Activity::Messages,
            ),
            MessageKind::Ctcp { command } => (
                TextEvent::CtcpRequest {
                    nick,
                    command: String::from_utf8_lossy(command).into_owned(),
                    args: text,
                },
                Activity::Events,
            ),
            MessageKind::CtcpReply { command } => (
                TextEvent::CtcpReply {
                    nick,
                    command: String::from_utf8_lossy(command).into_owned(),
                    args: text,
                },
                Activity::Events,
            ),
        };
        let line = self.line(event);
        // Actions keep the nick colour on the `*` in the left column.
        let line = if line.kind == LineKind::Action {
            line.colored(color)
        } else {
            line
        };
        let level = if highlight {
            Activity::Highlight
        } else {
            level
        };
        self.push(bi, line.at(m.time).highlighted(highlight), level);
    }

    fn server_text(&mut self, msg: Message) {
        let params: Vec<String> = msg.params.iter().map(|p| self.d(p)).collect();
        let (text, error) = match &msg.command {
            // Numerics start with our own nick.
            Command::Numeric(n) => (
                params.get(1..).unwrap_or_default().join(" "),
                (400..600).contains(n),
            ),
            Command::Verb(v) if v == "ERROR" => (params.join(" "), true),
            Command::Verb(v) => (format!("{v} {}", params.join(" ")), false),
        };
        if error {
            let bi = self.current_or_server();
            let line = self.line(TextEvent::ServerError { text });
            self.push(bi, line, Activity::Messages);
        } else {
            let line = self.line(TextEvent::ServerText { text });
            self.push(0, line, Activity::Events);
        }
    }
}

/// A policy duration for people: "30 days", "2 hours", "90 seconds".
fn human_duration(secs: u64) -> String {
    let (n, unit) = match secs {
        s if s >= 86_400 => (s / 86_400, "day"),
        s if s >= 3_600 => (s / 3_600, "hour"),
        s if s >= 60 => (s / 60, "minute"),
        s => (s, "second"),
    };
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{plural}")
}

/// Whole-word, case-insensitive mention of `nick` in `text`.
fn mentions(text: &str, nick: &str) -> bool {
    if nick.is_empty() {
        return false;
    }
    let is_nick_char = |c: char| c.is_alphanumeric() || "[]\\`_^{|}-".contains(c);
    let hay = text.to_lowercase();
    let needle = nick.to_lowercase();
    hay.match_indices(&needle).any(|(i, _)| {
        let before = hay[..i].chars().next_back();
        let after = hay[i + needle.len()..].chars().next();
        !before.is_some_and(is_nick_char) && !after.is_some_and(is_nick_char)
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use sanirc_client::{ClientCommand, ConnectionConfig, Security};
    use sanirc_config::Server;

    use super::*;
    use crate::network::NetworkSpec;

    /// A network whose connection is fed real server lines.
    struct Harness {
        net: Network,
        templates: Templates,
    }

    impl Harness {
        fn new() -> Self {
            Self::over(Security::Tls)
        }

        /// Connected over a transport secured like `security`.
        fn over(security: Security) -> Self {
            let mut client = ConnectionConfig::new("me");
            client.throttle = None;
            let spec = NetworkSpec {
                name: Some("test".into()),
                servers: vec![
                    Server {
                        host: "a.example".into(),
                        port: None,
                        tls: true,
                    },
                    Server {
                        host: "b.example".into(),
                        port: None,
                        tls: true,
                    },
                ],
                accept_invalid_cert: false,
                client,
                reconnect: true,
            };
            let mut net = Network::new(1, spec);
            net.port = 6697;
            net.conn.handle_connected(Instant::now(), security);
            let mut h = Self {
                net,
                templates: Templates::default(),
            };
            h.drain(None);
            h
        }

        /// Feed server lines (one per line of `lines`) and route the events.
        fn feed(&mut self, current: Option<usize>, lines: &str) -> Vec<Action> {
            for line in lines.lines().map(str::trim).filter(|l| !l.is_empty()) {
                let bytes = format!("{line}\r\n");
                self.net.conn.handle_bytes(bytes.as_bytes(), Instant::now());
            }
            self.drain(current)
        }

        /// Discard output and route all pending events.
        fn drain(&mut self, current: Option<usize>) -> Vec<Action> {
            while self.net.conn.poll_transmit(Instant::now()).is_some() {}
            let mut actions = Vec::new();
            while let Some(ev) = self.net.conn.poll_event() {
                actions.extend(route(&mut self.net, &self.templates, current, ev));
            }
            actions
        }

        fn register(&mut self) {
            self.feed(
                None,
                ":srv 001 me :Welcome
                 :srv 005 me CHANTYPES=# STATUSMSG=@+ PREFIX=(ov)@+ :are supported
                 :srv 376 me :End of MOTD",
            );
        }

        /// Register and join `#chan` with `bob` in it; returns its buffer index.
        fn in_channel(&mut self) -> usize {
            self.register();
            self.feed(
                None,
                ":me!u@h JOIN #chan
                 :srv 353 me = #chan :me bob
                 :srv 366 me #chan :End of NAMES",
            );
            self.buffer(b"#chan")
        }

        fn buffer(&self, target: &[u8]) -> usize {
            self.net.find(target).expect("buffer exists")
        }
    }

    /// The pushes among `actions` as (buffer, text event, level).
    fn pushes(actions: &[Action]) -> Vec<(usize, &TextEvent, Activity)> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Push {
                    buffer,
                    line,
                    level,
                } => Some((*buffer, line.event.as_ref()?, *level)),
                _ => None,
            })
            .collect()
    }

    fn only_push(actions: &[Action]) -> (usize, &Line, Activity) {
        let lines: Vec<_> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Push {
                    buffer,
                    line,
                    level,
                } => Some((*buffer, line, *level)),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 1, "expected one push, got {actions:?}");
        lines[0]
    }

    fn s(text: &str) -> String {
        text.to_string()
    }

    #[test]
    fn registration() {
        let mut h = Harness::new();
        h.net.attempts = 3;
        h.feed(None, ":srv 001 me :Welcome");
        let actions = h.feed(None, ":srv 376 me :End of MOTD");
        assert!(h.net.registered);
        assert_eq!(h.net.attempts, 0);
        let texts: Vec<&str> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Push {
                    buffer: 0, line, ..
                } => Some(line.body.text()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"Registered as me."), "{texts:?}");
    }

    #[test]
    fn self_join_creates_channel_and_takes_focus() {
        let mut h = Harness::new();
        h.register();
        h.net.pending_focus.push(b"#Chan".to_vec());
        let actions = h.feed(None, ":me!u@h JOIN #chan");
        let bi = h.buffer(b"#chan");
        assert_eq!(h.net.buffers[bi].kind, BufferKind::Channel);
        assert!(h.net.buffers[bi].joined);
        assert!(h.net.pending_focus.is_empty());
        assert!(matches!(actions[0], Action::Select(i) if i == bi));
        let (buffer, line, level) = only_push(&actions);
        assert_eq!((buffer, level), (bi, Activity::Events));
        assert!(matches!(line.event, Some(TextEvent::YouJoin { .. })));
    }

    #[test]
    fn join_without_pending_focus_does_not_select() {
        let mut h = Harness::new();
        h.register();
        let actions = h.feed(None, ":me!u@h JOIN #chan");
        assert!(!actions.iter().any(|a| matches!(a, Action::Select(_))));
    }

    #[test]
    fn channel_messages_and_highlights() {
        let mut h = Harness::new();
        let bi = h.in_channel();

        let actions = h.feed(None, ":bob!b@h PRIVMSG #chan :hello");
        let (buffer, line, level) = only_push(&actions);
        assert_eq!(
            (buffer, level, line.highlight),
            (bi, Activity::Messages, false)
        );
        assert_eq!(
            line.event,
            Some(TextEvent::ChannelMessage {
                nick: s("bob"),
                text: s("hello"),
            })
        );

        let actions = h.feed(None, ":bob!b@h PRIVMSG #chan :hey Me: look");
        let (_, line, level) = only_push(&actions);
        assert_eq!((level, line.highlight), (Activity::Highlight, true));

        // Bold codes around the nick still count; a longer word does not.
        let actions = h.feed(None, ":bob!b@h PRIVMSG #chan :\x02me\x02!");
        assert_eq!(only_push(&actions).2, Activity::Highlight);
        let actions = h.feed(None, ":bob!b@h PRIVMSG #chan :meme");
        assert_eq!(only_push(&actions).2, Activity::Messages);
    }

    #[test]
    fn statusmsg_goes_to_the_channel() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let actions = h.feed(None, ":bob!b@h PRIVMSG @#chan :ops only");
        assert_eq!(only_push(&actions).0, bi);
    }

    #[test]
    fn private_message_opens_query() {
        let mut h = Harness::new();
        h.register();
        let actions = h.feed(None, ":bob!b@h PRIVMSG me :hi");
        let qi = h.buffer(b"bob");
        assert_eq!(h.net.buffers[qi].kind, BufferKind::Query);
        let (buffer, line, level) = only_push(&actions);
        assert_eq!((buffer, level), (qi, Activity::Highlight));
        assert!(matches!(line.event, Some(TextEvent::PrivateMessage { .. })));
    }

    #[test]
    fn notices_go_to_query_current_or_server() {
        let mut h = Harness::new();
        let bi = h.in_channel();

        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, bi);
        let actions = h.feed(None, ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, 0);

        h.feed(None, ":bob!b@h PRIVMSG me :hi");
        let qi = h.buffer(b"bob");
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, qi);

        // Server names contain a dot; a bare `srv` would be a nick.
        let actions = h.feed(Some(bi), ":irc.example.org NOTICE me :maintenance");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, 0);
        assert!(matches!(line.event, Some(TextEvent::ServerNotice { .. })));
    }

    #[test]
    fn messages_before_registration_go_to_server_buffer() {
        let mut h = Harness::new();
        let actions = h.feed(None, ":bob!b@h PRIVMSG me :early");
        assert_eq!(only_push(&actions).0, 0);
        assert_eq!(h.net.buffers.len(), 1);
    }

    #[test]
    fn part_and_kick_clear_joined() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let actions = h.feed(None, ":me!u@h PART #chan :bye");
        assert!(!h.net.buffers[bi].joined);
        assert_eq!(
            only_push(&actions).1.event,
            Some(TextEvent::Part {
                nick: s("me"),
                host: s("u@h"),
                channel: s("#chan"),
                reason: Some(s("bye")),
            })
        );

        h.feed(None, ":me!u@h JOIN #chan");
        assert!(h.net.buffers[bi].joined);
        let actions = h.feed(None, ":op!o@h KICK #chan me :out");
        assert!(!h.net.buffers[bi].joined);
        let (buffer, line, level) = only_push(&actions);
        assert_eq!((buffer, level), (bi, Activity::Highlight));
        assert!(matches!(line.event, Some(TextEvent::YouKicked { .. })));
    }

    #[test]
    fn kick_of_someone_else_is_an_event() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let actions = h.feed(None, ":op!o@h KICK #chan bob :out");
        assert!(h.net.buffers[bi].joined);
        assert_eq!(only_push(&actions).2, Activity::Events);
    }

    #[test]
    fn nick_change_renames_query_and_fans_out() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        h.feed(None, ":bob!b@h PRIVMSG me :hi");
        let qi = h.buffer(b"bob");

        let actions = h.feed(None, ":bob!b@h NICK robert");
        assert_eq!(h.net.buffers[qi].target, b"robert");
        assert_eq!(h.net.buffers[qi].title.as_ref(), "robert");
        assert!(matches!(
            &actions[0],
            Action::Renamed { old, new } if old == b"bob" && new == b"robert"
        ));
        let mut buffers: Vec<usize> = pushes(&actions).iter().map(|p| p.0).collect();
        buffers.sort();
        assert_eq!(buffers, vec![bi, qi]);

        let actions = h.feed(None, ":robert!b@h QUIT :gone");
        let mut buffers: Vec<usize> = pushes(&actions).iter().map(|p| p.0).collect();
        buffers.sort();
        assert_eq!(buffers, vec![bi, qi]);
    }

    #[test]
    fn own_nick_change_also_shows_in_server_buffer() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let actions = h.feed(None, ":me!u@h NICK myself");
        let mut buffers: Vec<usize> = pushes(&actions).iter().map(|p| p.0).collect();
        buffers.sort();
        assert_eq!(buffers, vec![0, bi]);
        assert!(matches!(
            pushes(&actions)[0].1,
            TextEvent::YourNickChange { .. }
        ));
    }

    #[test]
    fn modes_go_to_channel_or_server_buffer() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let actions = h.feed(None, ":op!o@h MODE #chan +o bob");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, bi);
        assert_eq!(
            line.event,
            Some(TextEvent::Mode {
                setter: Some(s("op")),
                modes: s("+o bob"),
                target: s("#chan"),
            })
        );
        let actions = h.feed(Some(bi), ":me MODE me +i");
        assert_eq!(only_push(&actions).0, 0);
    }

    #[test]
    fn numerics_errors_go_to_current_buffer() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let actions = h.feed(Some(bi), ":srv 401 me nobody :No such nick");
        let (buffer, line, level) = only_push(&actions);
        assert_eq!((buffer, level), (bi, Activity::Messages));
        assert_eq!(
            line.event,
            Some(TextEvent::ServerError {
                text: s("nobody No such nick"),
            })
        );
        let actions = h.feed(Some(bi), ":srv 251 me :There are 3 users");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, 0);
        assert!(matches!(line.event, Some(TextEvent::ServerText { .. })));
    }

    #[test]
    fn raw_lines_only_with_raw_buffer() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let actions = h.feed(None, ":bob!b@h PRIVMSG #chan :\x02bold");
        assert!(pushes(&actions).iter().all(|p| p.0 == bi));

        let ri = h.net.buffer_for(BufferKind::Raw, RAW_TARGET);
        let bi = h.buffer(b"#chan");
        let actions = h.feed(None, ":bob!b@h PRIVMSG #chan :\x02bold");
        let raw: Vec<_> = pushes(&actions).into_iter().filter(|p| p.0 == ri).collect();
        assert_eq!(
            raw,
            vec![(
                ri,
                &TextEvent::RawIn {
                    line: s(":bob!b@h PRIVMSG #chan :\u{2402}bold"),
                },
                Activity::None
            )]
        );
        assert!(pushes(&actions).iter().any(|p| p.0 == bi));
    }

    #[test]
    fn unrequested_disconnect_reconnects() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        h.net.conn.handle_closed("reset by peer");
        let actions = h.drain(None);

        assert!(!h.net.registered);
        assert!(!h.net.buffers[bi].joined);
        assert_eq!(h.net.rejoin, vec![(b"#chan".to_vec(), None)]);
        assert_eq!(h.net.server_index, 0, "registered: keep the server");
        assert!(matches!(actions.last(), Some(Action::Reconnect)));
        let buffers: Vec<usize> = pushes(&actions).iter().map(|p| p.0).collect();
        assert_eq!(buffers, vec![0, bi]);
    }

    #[test]
    fn disconnect_before_registration_tries_next_server() {
        let mut h = Harness::new();
        h.net.rejoin = vec![(b"#old".to_vec(), None)];
        h.net.conn.handle_closed("refused");
        let actions = h.drain(None);
        assert_eq!(h.net.rejoin, vec![(b"#old".to_vec(), None)]);
        assert_eq!(h.net.server_index, 1);
        assert!(matches!(actions.last(), Some(Action::Reconnect)));
    }

    #[test]
    fn requested_disconnect_does_not_reconnect() {
        let mut h = Harness::new();
        h.in_channel();
        h.net.conn.command(ClientCommand::Quit(None));
        h.drain(None);
        h.net.conn.handle_closed("closed");
        let actions = h.drain(None);
        assert!(!actions.iter().any(|a| matches!(a, Action::Reconnect)));
        assert!(!pushes(&actions).is_empty());
    }

    #[test]
    fn sts_upgrade_reconnects_at_once() {
        let mut h = Harness::over(Security::Plaintext);
        let actions = h.feed(None, ":irc.a.example CAP * LS :sts=port=6697");
        assert_eq!(
            pushes(&actions)[0],
            (
                0,
                &TextEvent::StsUpgrade {
                    host: s("a.example"),
                    port: s("6697"),
                },
                Activity::Events
            )
        );
        assert!(matches!(actions.last(), Some(Action::ConnectNow)));
        assert!(!actions.iter().any(|a| matches!(a, Action::Reconnect)));
        assert_eq!(h.net.sts_upgrade, Some((s("a.example"), 6697)));
        assert_eq!(h.net.session_sts_port("A.EXAMPLE"), Some(6697));
        assert_eq!(h.net.session_sts_port("b.example"), None);
        assert!(!h.net.upgrading);
        assert_eq!(h.net.server_index, 0, "same server, now with TLS");
    }

    #[test]
    fn sts_policy_is_stored_and_rescheduled_on_close() {
        let mut h = Harness::new();
        let actions = h.feed(None, ":irc.a.example CAP * LS :sts=duration=86400");
        assert!(matches!(
            &actions[0],
            Action::StsPolicy { host, port: 6697, duration: 86400 } if host == "a.example"
        ));
        let (_, line, _) = only_push(&actions);
        assert!(
            line.body.text().ends_with("for the next 1 day."),
            "{}",
            line.body.text()
        );
        assert!(h.net.sts_seen);

        h.net.conn.handle_closed("reset");
        let actions = h.drain(None);
        let tail: Vec<_> = actions
            .iter()
            .filter(|a| !matches!(a, Action::Push { .. }))
            .collect();
        assert!(matches!(
            tail[..],
            [Action::StsReschedule { host }, Action::Reconnect] if host == "a.example"
        ));
        assert!(!h.net.sts_seen);
    }

    #[test]
    fn sts_policy_removal_is_not_rescheduled() {
        let mut h = Harness::new();
        let actions = h.feed(None, ":irc.a.example CAP * LS :sts=duration=0");
        assert!(matches!(&actions[0], Action::StsPolicy { duration: 0, .. }));
        assert!(!h.net.sts_seen);
        h.net.conn.handle_closed("reset");
        let actions = h.drain(None);
        assert!(
            !actions
                .iter()
                .any(|a| matches!(a, Action::StsReschedule { .. }))
        );
    }

    #[test]
    fn human_durations() {
        assert_eq!(human_duration(1), "1 second");
        assert_eq!(human_duration(90), "1 minute");
        assert_eq!(human_duration(7_200), "2 hours");
        assert_eq!(human_duration(2_592_000), "30 days");
    }

    #[test]
    fn mentions_whole_words_only() {
        assert!(mentions("me: hi", "me"));
        assert!(mentions("hi ME", "me"));
        assert!(mentions("(me)", "me"));
        assert!(!mentions("meme", "me"));
        assert!(!mentions("me_", "me"));
        assert!(!mentions("[me]", "me"));
        assert!(!mentions("anything", ""));
    }

    #[test]
    fn enrich_marks_channel_members_as_nicks() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let line = h
            .net
            .enrich(bi, Line::new(LineKind::Message, "x", "ask bob or alice"));
        assert_eq!(line.body.first_nick(), Some("bob"));
        assert_eq!(line.body.entities().count(), 1);

        let raw = Line::new(LineKind::Raw, ">>", "bob https://example.org");
        let raw = h.net.enrich(bi, raw);
        assert_eq!(raw.body.entities().count(), 0);
    }
}
