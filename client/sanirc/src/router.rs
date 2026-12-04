//! Routing of connection events: for each [`Event`], which buffer it goes to,
//! which line it becomes, what activity it raises and how the [`Network`]
//! changes. No GPUI context here; the workspace carries out the [`Action`]s.

use std::time::{Duration, Instant};

use gpui::Hsla;
use sanirc_client::proto::{Command, Message, ctcp, formatting};
use sanirc_client::{Event, MessageEvent, MessageKind, Typing};
use sanirc_config::{DisplaySettings, NoticeTarget, ReplyTarget, ServerNoticeTarget};
use sanirc_text::{Templates, TextEvent};

use crate::buffer::{Activity, BufferKind, Delivery, Line, LineKind};
use crate::network::{Network, RAW_TARGET, SERVER_NOTICES_TARGET, Typist, Unconfirmed};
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
    /// A channel or query buffer was created: fill it with its history before
    /// anything is pushed to it.
    Opened(usize),
    /// The answer for our message `echo` came (`echo-message`): mark its line,
    /// with the server's time if known.
    Settle {
        echo: u64,
        delivery: Delivery,
        time: Option<jiff::Timestamp>,
    },
    /// A line of a conversation, for the chat log and the history: filed under
    /// its protocol target (channel, or the other side of a private
    /// conversation), whatever buffer it was shown in.
    Record {
        target: Vec<u8>,
        query: bool,
        /// The IRC line, not yet redacted.
        raw: Vec<u8>,
        time: jiff::Timestamp,
        highlight: bool,
    },
}

/// Route one event of `net`. `current`: the selected buffer, if it belongs to
/// this network; errors without a better place go there. `display` decides
/// where notices and command replies go.
pub fn route(
    net: &mut Network,
    templates: &Templates,
    display: &DisplaySettings,
    current: Option<usize>,
    ev: Event,
) -> Vec<Action> {
    // The events of a received line follow its RawIn; remember the line so
    // conversation lines can be stored as sent. Anything else ends it.
    let raw_event = matches!(ev, Event::RawIn(_) | Event::RawOut(_));
    let mut r = Router {
        net,
        templates,
        display,
        current,
        actions: Vec::new(),
    };
    r.event(ev);
    if !raw_event {
        r.net.last_raw = None;
    }
    r.actions
}

struct Router<'a> {
    net: &'a mut Network,
    templates: &'a Templates,
    display: &'a DisplaySettings,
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

    /// `net.buffer_for`, announcing a newly created buffer (for its replay).
    fn open(&mut self, kind: BufferKind, target: &[u8]) -> usize {
        let before = self.net.buffers.len();
        let bi = self.net.buffer_for(kind, target);
        if self.net.buffers.len() > before {
            self.actions.push(Action::Opened(bi));
        }
        bi
    }

    /// The line being handled, if it is a `verb` line (it came with the event).
    fn raw_of(&self, verbs: &[&str]) -> Option<Vec<u8>> {
        let raw = self.net.last_raw.as_ref()?;
        let msg = Message::parse(raw).ok()?;
        verbs.iter().any(|v| msg.command.is(v)).then(|| raw.clone())
    }

    /// Store `line` under the conversation shown in buffer `bi`, if it is one.
    fn record_in(&mut self, bi: usize, raw: Option<Vec<u8>>, line: &Line) {
        let b = &self.net.buffers[bi];
        if matches!(b.kind, BufferKind::Channel | BufferKind::Query) {
            let (target, query) = (b.target.clone(), b.kind == BufferKind::Query);
            self.record(&target, query, raw, line);
        }
    }

    /// Store `line` (just pushed somewhere) under the conversation `target`.
    fn record(&mut self, target: &[u8], query: bool, raw: Option<Vec<u8>>, line: &Line) {
        if let Some(raw) = raw {
            self.actions.push(Action::Record {
                target: target.to_vec(),
                query,
                raw,
                time: line.time,
                highlight: line.highlight,
            });
        }
    }

    /// `+typing` from someone: `active` is kept per buffer until it lapses
    /// (6 s); `paused` and `done` end it, as does speaking or leaving.
    fn typing(&mut self, source: &sanirc_client::proto::Source, target: &[u8], state: Typing) {
        let st = self.net.conn.state();
        // A private one is about their query.
        let place = if st.is_me(target) {
            source.nick().to_vec()
        } else {
            target.to_vec()
        };
        let key = st.casemapping().fold(&place);
        let nick = self.d(source.nick());
        self.net.stop_typing(source.nick(), Some(&place));
        if state != Typing::Active {
            return;
        }
        self.net.typing.entry(key).or_default().push(Typist {
            nick,
            until: Instant::now() + Duration::from_secs(6),
        });
    }

    /// A notify-list nick came online or went offline: its state, and a line
    /// in the server buffer (not for a first state of offline: no news).
    fn notify(&mut self, nick: Vec<u8>, userhost: Option<Vec<u8>>, online: bool, initial: bool) {
        let now = jiff::Timestamp::now();
        let key = self.net.conn.state().key(&nick);
        let nick = self.d(&nick);
        let userhost = userhost.map(|u| self.d(&u));
        let state = self.net.notify.entry(key).or_default();
        state.nick = nick.clone();
        state.online = Some(online);
        if online {
            state.last_online = Some(now);
            if userhost.is_some() {
                state.userhost = userhost.clone();
            }
        } else if !initial {
            state.last_offline = Some(now);
        }
        if initial && !online {
            return;
        }
        let network = self.net.label().to_string();
        let event = if online {
            TextEvent::NotifyOnline {
                nick,
                host: userhost.unwrap_or_else(|| "?".into()),
                network,
            }
        } else {
            TextEvent::NotifyOffline { nick, network }
        };
        let line = self.line(event);
        self.push(0, line, Activity::Events);
    }

    fn settle(&mut self, echo: u64, delivery: Delivery, time: Option<jiff::Timestamp>) {
        self.actions.push(Action::Settle {
            echo,
            delivery,
            time,
        });
    }

    /// The log entry of a message of ours, once its fate is known.
    fn log_own(
        &mut self,
        target: Vec<u8>,
        query: bool,
        raw: Vec<u8>,
        time: Option<jiff::Timestamp>,
    ) {
        self.actions.push(Action::Record {
            target,
            query,
            raw,
            time: time.unwrap_or_else(jiff::Timestamp::now),
            highlight: false,
        });
    }

    /// The selected buffer if it belongs to this network, else the server buffer.
    /// Our user modes for display: `+ix`, or "none".
    fn own_modes(&self) -> String {
        let modes = self.net.conn.state().user_mode_string();
        if modes.is_empty() {
            "none".into()
        } else {
            modes
        }
    }

    fn current_or_server(&self) -> usize {
        self.current.unwrap_or(0)
    }

    /// Where a reply to a typed command goes. `origin`: the buffer it was typed
    /// in, if known and on this network.
    fn reply_buffer(&self, origin: Option<&[u8]>) -> usize {
        match self.display.reply_target {
            ReplyTarget::Server => 0,
            ReplyTarget::Current => origin
                .and_then(|o| self.net.find(o))
                .unwrap_or_else(|| self.current_or_server()),
        }
    }

    /// Where a notice from the user `nick` to us goes.
    fn notice_buffer(&self, nick: &[u8]) -> usize {
        match self.display.notice_target {
            NoticeTarget::Server => 0,
            NoticeTarget::Current => self.current_or_server(),
            NoticeTarget::Smart => {
                let net = &*self.net;
                let st = net.conn.state();
                let shares = |bi: usize| {
                    let b = &net.buffers[bi];
                    b.kind == BufferKind::Channel
                        && b.joined
                        && st
                            .channel(&b.target)
                            .is_some_and(|c| c.members.contains_key(&st.key(nick)))
                };
                let query = net
                    .find(nick)
                    .filter(|&bi| net.buffers[bi].kind == BufferKind::Query);
                // The shared channel with the newest line.
                let shared = || {
                    (1..net.buffers.len())
                        .filter(|&bi| shares(bi))
                        .max_by_key(|&bi| net.buffers[bi].lines.back().map(|l| l.time))
                };
                query
                    .or(self.current.filter(|&bi| shares(bi)))
                    .or_else(shared)
                    .unwrap_or_else(|| self.current_or_server())
            }
        }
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
            Event::RawIn(bytes) => {
                self.raw_line(false, &bytes, theme::dim());
                self.net.last_raw = Some(bytes);
            }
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
                let bi = self.open(BufferKind::Channel, &channel);
                self.record(&channel, false, self.raw_of(&["JOIN"]), &line);
                let net = &mut *self.net;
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
                    self.record(&channel, false, self.raw_of(&["PART"]), &line);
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
                    self.record(&channel, false, self.raw_of(&["KICK"]), &line);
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
                self.net.stop_typing(source.nick(), None);
                let mut targets: Vec<usize> =
                    channels.iter().filter_map(|c| self.net.find(c)).collect();
                targets.extend(self.net.find(source.nick()));
                let raw = self.raw_of(&["QUIT"]);
                for bi in targets {
                    self.record_in(bi, raw.clone(), &line);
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
                let raw = self.raw_of(&["NICK"]);
                // A query with the renamed user follows the new nick. Its logs
                // don't (nicks get reused): the change is stored in the old
                // nick's conversation, and below, as the first line of the new
                // one's.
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
                        self.record(&old, true, raw.clone(), &line);
                    }
                }
                for bi in targets {
                    self.record_in(bi, raw.clone(), &line);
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
                let bi = self.open(BufferKind::Channel, &channel);
                // Only changes (TOPIC lines), not the topic shown on join.
                self.record(&channel, false, self.raw_of(&["TOPIC"]), &line);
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
            // Our own user modes: all of them now, in the server buffer.
            Event::Mode { target, .. }
                if !self.net.conn.state().isupport.is_channel(&target)
                    && self.net.conn.state().is_me(&target) =>
            {
                let line = self.line(TextEvent::UserModes {
                    modes: self.own_modes(),
                });
                self.push(0, line, Activity::Events);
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
                    // Mode changes (MODE lines), not the modes shown on join.
                    self.record_in(bi, self.raw_of(&["MODE"]), &line);
                    self.push(bi, line, Activity::Events);
                }
            }
            Event::Lag(rtt) => self.net.lag = Some(rtt),
            Event::RequestDone { id } => {
                self.net.requests.remove(&id);
            }
            Event::CtcpFlood { pause } => {
                let line = Line::error(format!(
                    "Too many CTCP requests: none are answered for {} s.",
                    pause.as_secs()
                ));
                self.push(0, line, Activity::Events);
            }
            Event::Notify {
                nick,
                userhost,
                online,
                initial,
            } => self.notify(nick, userhost, online, initial),
            Event::Typing {
                source,
                target,
                state,
            } => self.typing(&source, &target, state),
            Event::RealnameChanged { source, realname } => {
                let st = self.net.conn.state();
                let me = st.is_me(source.nick());
                let key = st.key(source.nick());
                let mut targets: Vec<usize> = st
                    .channels()
                    .filter(|c| c.members.contains_key(&key))
                    .filter_map(|c| self.net.find(&c.name))
                    .collect();
                targets.extend(self.net.find(source.nick()));
                if me {
                    targets = vec![0];
                }
                let line = self.line(TextEvent::RealnameChange {
                    nick: self.d(source.nick()),
                    realname: self.d(&realname),
                });
                for bi in targets {
                    self.push(bi, line.clone(), Activity::Events);
                }
            }
            Event::Invited {
                source,
                target,
                channel,
            } => {
                let (nick, chan) = (self.d(source.nick()), self.d(&channel));
                if self.net.conn.state().is_me(&target) {
                    // To us: where we are looking, as a highlight; the
                    // channel name is a link to join it.
                    let line = self.line(TextEvent::InviteReceived {
                        nick,
                        channel: chan,
                    });
                    let bi = self.current_or_server();
                    self.push(bi, line, Activity::Highlight);
                } else if let Some(bi) = self.net.find(&channel) {
                    // invite-notify: someone else, into a channel we're in.
                    let line = self.line(TextEvent::InvitedOther {
                        nick,
                        target: self.d(&target),
                        channel: chan,
                    });
                    self.push(bi, line, Activity::Events);
                }
            }
            Event::Echo { id, time, .. } => {
                self.settle(id, Delivery::Sent, time);
                // Logged now, as the server relayed it: in its order, with
                // its time and msgid.
                if let Some(u) = self.net.unconfirmed.remove(&id) {
                    let raw = self.raw_of(&["PRIVMSG", "NOTICE"]).unwrap_or(u.raw);
                    self.log_own(u.target, u.query, raw, time);
                }
            }
            Event::EchoLate { id } => self.settle(id, Delivery::Late, None),
            // Not delivered: not logged.
            Event::EchoFailed { id, .. } => {
                self.net.unconfirmed.remove(&id);
                self.settle(id, Delivery::Failed, None);
            }
            // Probably delivered: logged as sent.
            Event::EchoAbandoned { id } => {
                self.settle(id, Delivery::Unconfirmed, None);
                if let Some(u) = self.net.unconfirmed.remove(&id) {
                    self.log_own(u.target, u.query, u.raw, None);
                }
            }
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
                banned,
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
                net.replies.clear();
                net.requests.clear();
                for state in net.notify.values_mut() {
                    state.online = None;
                }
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
                } else if banned.is_some() {
                    // Retrying would only be refused again, and some networks
                    // answer repeated attempts with a longer ban.
                    let line = Line::error(
                        "Not reconnecting: the server banned this connection (see its reason \
                         above). /reconnect tries again.",
                    );
                    self.push(0, line, Activity::Highlight);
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
            self.open(BufferKind::Channel, chan_target)
        } else if m.from_self {
            self.net
                .find(&m.target)
                .unwrap_or_else(|| self.current_or_server())
        } else if from_server
            && registered
            && m.kind == MessageKind::Notice
            && self.display.server_notice_target == ServerNoticeTarget::Dedicated
        {
            self.net
                .buffer_for(BufferKind::ServerNotices, SERVER_NOTICES_TARGET)
        } else if from_server || !registered {
            0
        } else {
            match m.kind {
                MessageKind::Privmsg | MessageKind::Action => {
                    self.open(BufferKind::Query, &nick_bytes)
                }
                MessageKind::Notice => self.notice_buffer(&nick_bytes),
                // Answers a CTCP request the user sent.
                MessageKind::CtcpReply { .. } => self.reply_buffer(None),
                MessageKind::Ctcp { .. } => self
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
            // Our own (the echo of `/ctcp` or `/ping`): what we sent.
            MessageKind::Ctcp { command } if m.from_self => (
                TextEvent::CtcpSent {
                    target: self.d(&m.target),
                    command: String::from_utf8_lossy(command).into_owned(),
                    args: text,
                },
                Activity::None,
            ),
            MessageKind::Ctcp { command } => (
                TextEvent::CtcpRequest {
                    nick,
                    command: String::from_utf8_lossy(command).into_owned(),
                    args: text,
                },
                Activity::Events,
            ),
            // The answer to a `/ping` of ours: the round trip.
            MessageKind::CtcpReply { command }
                if command == b"PING"
                    && let Some(rtt) = self.net.ping_answered(&text, Instant::now()) =>
            {
                (
                    TextEvent::CtcpPingReply {
                        nick,
                        seconds: format!("{:.3}", rtt.as_secs_f64()),
                    },
                    Activity::Events,
                )
            }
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
        // Someone who speaks has stopped typing there.
        if !m.from_self && !from_server {
            let place = if is_channel {
                chan_target.to_vec()
            } else {
                nick_bytes.clone()
            };
            self.net.stop_typing(&nick_bytes, Some(&place));
        }
        let mut line = line.at(m.time).highlighted(highlight);
        if let Some(id) = m.pending {
            line = line.pending(id);
        }
        // Conversations are stored under their protocol target, wherever the
        // line was shown. Server notices and CTCP aren't conversation.
        let conversation = matches!(
            m.kind,
            MessageKind::Privmsg | MessageKind::Action | MessageKind::Notice
        ) && registered
            && !from_server;
        if conversation {
            let target = if is_channel {
                chan_target.to_vec()
            } else if m.from_self {
                m.target.clone()
            } else {
                nick_bytes.clone()
            };
            let raw = self.message_raw(&m);
            match (m.pending, raw) {
                // Logged once the server confirms it (or it's given up).
                (Some(id), Some(raw)) => {
                    self.net.unconfirmed.insert(
                        id,
                        Unconfirmed {
                            target,
                            query: !is_channel,
                            raw,
                        },
                    );
                }
                (_, raw) => self.record(&target, !is_channel, raw, &line),
            }
        }
        self.push(bi, line, level);
    }

    /// The IRC line of a message: the received one, or for our own messages
    /// without `echo-message` (shown locally), one built from the event.
    fn message_raw(&self, m: &MessageEvent) -> Option<Vec<u8>> {
        let received = self.raw_of(&["PRIVMSG", "NOTICE"]).filter(|raw| {
            // A message of ours must be its echo, not some unrelated line.
            !m.from_self
                || Message::parse(raw).is_ok_and(|msg| {
                    let own = &self.net.conn.state().nick;
                    msg.source
                        .as_ref()
                        .is_some_and(|s| self.net.same_name(s.nick(), own))
                })
        });
        if received.is_some() || !m.from_self {
            return received;
        }
        let (verb, text) = match m.kind {
            MessageKind::Privmsg => ("PRIVMSG", m.text.clone()),
            MessageKind::Action => ("PRIVMSG", ctcp::encode("ACTION", &m.text)),
            MessageKind::Notice => ("NOTICE", m.text.clone()),
            _ => return None,
        };
        let msg = Message {
            tags: Default::default(),
            source: m.source.clone(),
            command: Command::Verb(verb.into()),
            params: vec![m.target.clone(), text],
        };
        let mut raw = msg.encode().ok()?;
        raw.truncate(raw.len().saturating_sub(2));
        Some(raw)
    }

    fn server_text(&mut self, msg: Message) {
        let params: Vec<String> = msg.params.iter().map(|p| self.d(p)).collect();
        // A reply to a command the user typed goes where it was typed: by
        // its label (labeled-response), else matched by kind.
        let labeled = msg
            .tags
            .get("label")
            .and_then(sanirc_client::request_id)
            .and_then(|id| self.net.requests.get(&id).cloned());
        let reply_to = match (&msg.command, labeled) {
            (_, Some(origin)) => Some(origin),
            (Command::Numeric(n), None) => self
                .net
                .replies
                .answer(*n, msg.params.get(1..).unwrap_or_default()),
            (Command::Verb(_), None) => None,
        };
        // MONITOR (730/731) and KNOCK (710): readable, and a knock goes to
        // its channel.
        if let Command::Numeric(n @ (730 | 731 | 710)) = msg.command {
            let text = match n {
                730 => format!("Online: {}", monitored(params.get(1))),
                731 => format!(
                    "Offline: {}",
                    params.get(1).map_or("", |s| s).replace(',', ", ")
                ),
                _ => {
                    let who = params.get(2).map_or("someone", |s| s);
                    let what = params.get(3).map_or("has asked for an invite", |s| s);
                    format!("{who} {what}")
                }
            };
            let bi = match (n, &reply_to) {
                (_, Some(origin)) => self.reply_buffer(origin.as_deref()),
                (710, None) => msg
                    .params
                    .get(1)
                    .and_then(|chan| self.net.find(chan))
                    .unwrap_or(0),
                _ => 0,
            };
            let line = self.line(TextEvent::ServerText { text });
            let level = if n == 710 {
                Activity::Messages
            } else {
                Activity::Events
            };
            self.push(bi, line, level);
            return;
        }
        // Our user modes, asked for: the core has them already.
        if msg.command == Command::Numeric(221) {
            let line = self.line(TextEvent::UserModes {
                modes: self.own_modes(),
            });
            let bi = reply_to.map_or(0, |origin| self.reply_buffer(origin.as_deref()));
            self.push(bi, line, Activity::Events);
            return;
        }
        let (text, error) = match &msg.command {
            // Numerics start with our own nick.
            Command::Numeric(n) => (
                params.get(1..).unwrap_or_default().join(" "),
                (400..600).contains(n),
            ),
            Command::Verb(v) if v == "ERROR" => (params.join(" "), true),
            Command::Verb(v) => (format!("{v} {}", params.join(" ")), false),
        };
        let line = if error {
            self.line(TextEvent::ServerError { text })
        } else {
            self.line(TextEvent::ServerText { text })
        };
        let (bi, level) = match (reply_to, error) {
            (Some(origin), _) => (self.reply_buffer(origin.as_deref()), Activity::Messages),
            (None, true) => (self.current_or_server(), Activity::Messages),
            (None, false) => (0, Activity::Events),
        };
        self.push(bi, line, level);
    }
}

/// `730`'s list (`nick!user@host,…`) as `nick (user@host), …`.
fn monitored(list: Option<&String>) -> String {
    list.map_or("", |s| s)
        .split(',')
        .filter(|e| !e.is_empty())
        .map(|e| match e.split_once('!') {
            Some((nick, userhost)) => format!("{nick} ({userhost})"),
            None => e.to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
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
        display: DisplaySettings,
    }

    impl Harness {
        fn new() -> Self {
            Self::over(Security::Tls)
        }

        /// Connected over a transport secured like `security`.
        fn over(security: Security) -> Self {
            Self::configured(security, |_| {})
        }

        /// Like [`over`](Self::over), with the client configured by `f`.
        fn configured(security: Security, f: impl FnOnce(&mut ConnectionConfig)) -> Self {
            let mut client = ConnectionConfig::new("me");
            client.throttle = None;
            f(&mut client);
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
                client_cert: None,
                client,
                reconnect: true,
                log: true,
                restore_session: None,
                log_folder: None,
                connect_commands: Vec::new(),
            };
            let mut net = Network::new(1, spec);
            net.port = 6697;
            net.conn.handle_connected(Instant::now(), security);
            let mut h = Self {
                net,
                templates: Templates::default(),
                display: DisplaySettings::default(),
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
                let (net, templates, display) = (&mut self.net, &self.templates, &self.display);
                actions.extend(route(net, templates, display, current, ev));
            }
            actions
        }

        /// The user typed `line` in buffer `origin`.
        fn typed(&mut self, line: &str, origin: usize) {
            let target = self.net.buffers[origin].target.clone();
            self.net.replies.sent(line, Some(target), Instant::now());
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
        // Filled with its history first, then stored, selected and shown.
        assert!(matches!(actions[0], Action::Opened(i) if i == bi));
        assert!(
            matches!(&actions[1], Action::Record { target, query: false, .. } if target == b"#chan")
        );
        assert!(matches!(actions[2], Action::Select(i) if i == bi));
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
    fn smart_notices_prefer_query_then_shared_channel_then_current() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        h.feed(
            None,
            ":me!u@h JOIN #other
             :srv 353 me = #other :me bob carol
             :srv 366 me #other :End of NAMES",
        );
        let other = h.buffer(b"#other");
        h.feed(None, ":carol!c@h PRIVMSG #other :latest");

        // The current buffer, being a channel bob is in.
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, bi);
        // Elsewhere: the shared channel with the newest line.
        let actions = h.feed(None, ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, other);
        // Nobody we share a channel with: the current buffer, else the server buffer.
        let actions = h.feed(Some(bi), ":dave!d@h NOTICE me :hello");
        assert_eq!(only_push(&actions).0, bi);
        let actions = h.feed(None, ":dave!d@h NOTICE me :hello");
        assert_eq!(only_push(&actions).0, 0);

        h.feed(None, ":bob!b@h PRIVMSG me :hi");
        let qi = h.buffer(b"bob");
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, qi);
    }

    #[test]
    fn notice_target_current_and_server() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        h.feed(None, ":bob!b@h PRIVMSG me :hi");

        h.display.notice_target = NoticeTarget::Current;
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, bi, "even with a query open");
        let actions = h.feed(None, ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, 0);

        h.display.notice_target = NoticeTarget::Server;
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :psst");
        assert_eq!(only_push(&actions).0, 0);
        // Channel notices stay in the channel whatever the setting.
        let actions = h.feed(None, ":bob!b@h NOTICE #chan :all of you");
        assert_eq!(only_push(&actions).0, bi);
    }

    #[test]
    fn server_notices_go_to_server_buffer() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        // Server names contain a dot; a bare `srv` would be a nick.
        let actions = h.feed(Some(bi), ":irc.example.org NOTICE me :maintenance");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, 0);
        assert!(matches!(line.event, Some(TextEvent::ServerNotice { .. })));
        // With the setting: a buffer of their own, made on the first one.
        h.display.server_notice_target = ServerNoticeTarget::Dedicated;
        let actions = h.feed(Some(bi), ":irc.example.org NOTICE me :*** Notice -- a kill");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(h.net.buffers[buffer].kind, BufferKind::ServerNotices);
        assert!(matches!(line.event, Some(TextEvent::ServerNotice { .. })));
        let actions = h.feed(
            Some(bi),
            ":irc.example.org NOTICE me :*** Notice -- another",
        );
        assert_eq!(only_push(&actions).0, buffer);
        // Notices from users still go where they did.
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :hi");
        assert_ne!(only_push(&actions).0, buffer);
    }

    #[test]
    fn typed_command_replies_go_where_typed() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        h.typed("WHOIS bob", bi);
        let actions = h.feed(
            None,
            ":srv 311 me bob b h * :Bob
             :srv 318 me bob :End of WHOIS",
        );
        let buffers: Vec<usize> = pushes(&actions).iter().map(|p| p.0).collect();
        assert_eq!(buffers, vec![bi, bi]);
        assert_eq!(pushes(&actions)[0].2, Activity::Messages);

        // Unrequested: the server buffer.
        let actions = h.feed(Some(bi), ":srv 311 me bob b h * :Bob");
        assert_eq!(only_push(&actions).0, 0);

        // The buffer was closed meanwhile: the current one.
        h.typed("TIME", bi);
        h.net.buffers.remove(bi);
        let actions = h.feed(None, ":srv 391 me srv :noon");
        assert_eq!(only_push(&actions).0, 0);

        h.display.reply_target = ReplyTarget::Server;
        let bi = h.in_channel();
        h.typed("WHOIS bob", bi);
        let actions = h.feed(Some(bi), ":srv 318 me bob :End of WHOIS");
        assert_eq!(only_push(&actions).0, 0);
    }

    #[test]
    fn ping_round_trip_own_ctcp_and_flood() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        // A reply to our /ping: the round trip; another PING reply: as it is.
        h.net.ping_sent("1733".into(), Instant::now());
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :\x01PING 1733\x01");
        let (_, line, _) = only_push(&actions);
        assert!(matches!(
            &line.event,
            Some(TextEvent::CtcpPingReply { nick, .. }) if nick == "bob"
        ));
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :\x01PING 99\x01");
        assert!(matches!(
            only_push(&actions).1.event,
            Some(TextEvent::CtcpReply { .. })
        ));
        // The echo of our own CTCP: what we sent, not a request to us.
        let actions = h.feed(Some(bi), ":me!u@h PRIVMSG #chan :\x01PING 5\x01");
        let (buffer, line, level) = only_push(&actions);
        assert_eq!((buffer, level), (bi, Activity::None));
        assert!(matches!(line.event, Some(TextEvent::CtcpSent { .. })));
        // Six requests at once (more than the default 5): a warning in the
        // server buffer.
        let flood = ":bob!b@h PRIVMSG me :\x01VERSION\x01\n".repeat(6);
        let actions = h.feed(Some(bi), &flood);
        let warnings: Vec<&Line> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Push {
                    buffer: 0, line, ..
                } if line.kind == LineKind::Error => Some(line),
                _ => None,
            })
            .collect();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].body.text().contains("CTCP"));
    }

    #[test]
    fn own_user_modes() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let modes = |actions: &[Action]| {
            let (buffer, line, _) = only_push(actions);
            match &line.event {
                Some(TextEvent::UserModes { modes }) => (buffer, modes.clone()),
                other => panic!("{other:?}"),
            }
        };
        // All of them after each change, in the server buffer.
        let actions = h.feed(Some(bi), ":me!u@h MODE me +ix");
        assert_eq!(modes(&actions), (0, "+ix".to_string()));
        let actions = h.feed(Some(bi), ":me!u@h MODE me -x");
        assert_eq!(modes(&actions), (0, "+i".to_string()));
        let actions = h.feed(Some(bi), ":me!u@h MODE me -i");
        assert_eq!(modes(&actions), (0, "none".to_string()));
        // Asked for (221).
        let actions = h.feed(Some(bi), ":srv 221 me +w");
        assert_eq!(modes(&actions).1, "+w");
        // Someone else's: still a mode change.
        let actions = h.feed(Some(bi), ":srv MODE #chan +m");
        assert!(matches!(
            only_push(&actions).1.event,
            Some(TextEvent::Mode { .. })
        ));
    }

    #[test]
    fn ctcp_replies_follow_reply_target() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :\x01VERSION x 1.0\x01");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, bi);
        assert!(matches!(line.event, Some(TextEvent::CtcpReply { .. })));
        h.display.reply_target = ReplyTarget::Server;
        let actions = h.feed(Some(bi), ":bob!b@h NOTICE me :\x01VERSION x 1.0\x01");
        assert_eq!(only_push(&actions).0, 0);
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
    fn typing_setname_and_invites() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let now = Instant::now();
        let typists = |h: &Harness, target: &[u8]| -> Vec<String> {
            h.net
                .typists(target, now)
                .iter()
                .map(|t| t.nick.clone())
                .collect()
        };
        assert!(pushes(&h.feed(Some(bi), "@+typing=active :bob!b@h TAGMSG #chan")).is_empty());
        h.feed(Some(bi), "@+typing=active :carol!c@h TAGMSG #chan");
        assert_eq!(typists(&h, b"#chan"), [s("bob"), s("carol")]);
        // Pausing ends it, as does speaking.
        h.feed(Some(bi), "@+typing=paused :carol!c@h TAGMSG #chan");
        assert_eq!(typists(&h, b"#chan"), [s("bob")]);
        h.feed(Some(bi), ":bob!b@h PRIVMSG #chan :hi");
        assert!(typists(&h, b"#chan").is_empty());
        // Private typing is about their query.
        h.feed(Some(bi), "@+typing=active :bob!b@h TAGMSG me");
        assert_eq!(typists(&h, b"Bob"), [s("bob")]);
        h.feed(Some(bi), "@+typing=done :bob!b@h TAGMSG me");
        assert!(typists(&h, b"bob").is_empty());

        // A real name change shows where they are.
        let actions = h.feed(Some(bi), ":bob!b@h SETNAME :Bob B.");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, bi);
        assert_eq!(
            line.event,
            Some(TextEvent::RealnameChange {
                nick: s("bob"),
                realname: s("Bob B."),
            })
        );
        // An invite to us: where we look, as a highlight.
        let actions = h.feed(Some(bi), ":bob!b@h INVITE me #secret");
        let (buffer, line, level) = only_push(&actions);
        assert_eq!((buffer, level), (bi, Activity::Highlight));
        assert!(matches!(line.event, Some(TextEvent::InviteReceived { .. })));
        // Someone else invited (invite-notify): in that channel.
        let actions = h.feed(None, ":bob!b@h INVITE carol #chan");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, bi);
        assert!(matches!(line.event, Some(TextEvent::InvitedOther { .. })));
    }

    #[test]
    fn notify_changes_show_and_are_kept() {
        let mut h = Harness::configured(Security::Tls, |c| {
            c.notify = vec!["bob".into(), "carol".into()]
        });
        h.feed(
            None,
            ":srv 001 me :Welcome
             :srv 005 me MONITOR=100 :are supported
             :srv 376 me :End of MOTD",
        );
        // A first offline is no news; coming online is.
        let actions = h.feed(None, ":srv 731 me :bob,carol");
        assert!(pushes(&actions).is_empty());
        let actions = h.feed(None, ":srv 730 me :bob!~b@host");
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, 0);
        assert_eq!(
            line.event,
            Some(TextEvent::NotifyOnline {
                nick: s("bob"),
                host: s("~b@host"),
                network: s("test"),
            })
        );
        let key = h.net.conn.state().key(b"bob");
        let state = h.net.notify[&key].clone();
        assert_eq!(
            (state.online, state.userhost.as_deref()),
            (Some(true), Some("~b@host"))
        );
        assert!(state.last_online.is_some());
        let actions = h.feed(None, ":srv 731 me :bob");
        assert!(matches!(
            only_push(&actions).1.event,
            Some(TextEvent::NotifyOffline { .. })
        ));
        assert!(h.net.notify[&key].last_offline.is_some());
        // Disconnected: not known any more.
        h.net.conn.handle_closed("gone");
        h.drain(None);
        assert_eq!(h.net.notify[&key].online, None);
    }

    #[test]
    fn labeled_replies_go_where_typed() {
        let mut h = Harness::new();
        h.feed(
            None,
            ":srv CAP * LS :batch labeled-response
             :srv CAP me ACK :batch labeled-response",
        );
        let bi = h.in_channel();
        // Two requests in flight: one typed in #chan, one in the server buffer.
        h.net.requests.insert(1, Some(b"#chan".to_vec()));
        h.net.requests.insert(2, Some(Vec::new()));
        let actions = h.feed(
            None,
            "@label=sanirc-r2 :srv BATCH +b labeled-response
             @batch=b :srv 311 me bob ~b host * :Bob
             @batch=b :srv 318 me bob :End of /WHOIS list
             :srv BATCH -b
             @label=sanirc-r1 :srv 311 me carol ~c host * :Carol",
        );
        let buffers: Vec<usize> = pushes(&actions).iter().map(|(b, ..)| *b).collect();
        assert_eq!(buffers, [0, 0, bi]);
        // Done: forgotten.
        assert!(!h.net.requests.contains_key(&2));
        assert!(!h.net.requests.contains_key(&1));
    }

    #[test]
    fn monitor_and_knock_read_well() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        // As the answer to a typed MONITOR S (labeled); unasked ones are
        // notify-list events instead.
        let actions = h.feed(
            Some(bi),
            "@label=sanirc-r9 :srv 730 me :bob!~b@h1,carol!~c@h2",
        );
        let (buffer, line, _) = only_push(&actions);
        assert_eq!(buffer, 0);
        assert_eq!(
            line.event,
            Some(TextEvent::ServerText {
                text: s("Online: bob (~b@h1), carol (~c@h2)"),
            })
        );
        let actions = h.feed(Some(bi), "@label=sanirc-r9 :srv 731 me :bob,carol");
        let (_, line, _) = only_push(&actions);
        assert_eq!(
            line.event,
            Some(TextEvent::ServerText {
                text: s("Offline: bob, carol"),
            })
        );
        // A knock goes to the channel it is about.
        let actions = h.feed(None, ":srv 710 me #chan kim!~k@h :has asked for an invite");
        let (buffer, line, level) = only_push(&actions);
        assert_eq!((buffer, level), (bi, Activity::Messages));
        assert_eq!(
            line.event,
            Some(TextEvent::ServerText {
                text: s("kim!~k@h has asked for an invite"),
            })
        );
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
    fn ban_does_not_reconnect() {
        let mut h = Harness::new();
        h.in_channel();
        h.feed(None, ":srv 465 me :You are banned from this server");
        h.net.conn.handle_closed("closed");
        let actions = h.drain(None);
        assert!(!actions.iter().any(|a| matches!(a, Action::Reconnect)));
        let errors: Vec<&str> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Push {
                    buffer: 0, line, ..
                } if line.kind == LineKind::Error => Some(line.body.text()),
                _ => None,
            })
            .collect();
        assert!(
            errors.iter().any(|t| t.starts_with("Not reconnecting")),
            "{errors:?}"
        );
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

    /// The records among `actions` as (target, query, raw line).
    fn records(actions: &[Action]) -> Vec<(String, bool, String)> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Record {
                    target, query, raw, ..
                } => Some((
                    String::from_utf8_lossy(target).into_owned(),
                    *query,
                    String::from_utf8_lossy(raw).into_owned(),
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn conversations_are_recorded_by_protocol_target() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        let line = ":bob!b@h PRIVMSG #chan :hello";
        assert_eq!(records(&h.feed(None, line)), [(s("#chan"), false, s(line))]);
        // Shown in the current channel, stored under bob.
        let line = ":bob!b@h NOTICE me :psst";
        let actions = h.feed(Some(bi), line);
        assert_eq!(only_push(&actions).0, bi);
        assert_eq!(records(&actions), [(s("bob"), true, s(line))]);
        // A QUIT goes to every channel it is shown in.
        let line = ":bob!b@h QUIT :bye";
        assert_eq!(records(&h.feed(None, line)), [(s("#chan"), false, s(line))]);
    }

    #[test]
    fn query_nick_change_is_recorded_under_both_nicks() {
        let mut h = Harness::new();
        h.in_channel();
        h.feed(None, ":bob!b@h PRIVMSG me :hi");
        let line = ":bob!b@h NICK robert";
        let mut recs = records(&h.feed(None, line));
        recs.sort();
        assert_eq!(
            recs,
            [
                (s("#chan"), false, s(line)),
                (s("bob"), true, s(line)),
                (s("robert"), true, s(line)),
            ]
        );
    }

    #[test]
    fn non_conversation_lines_are_not_recorded() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        h.typed("WHOIS bob", bi);
        for line in [
            ":srv 311 me bob b h * :Bob",
            ":srv 318 me bob :End of WHOIS",
            ":irc.example.org NOTICE me :maintenance",
            ":bob!b@h PRIVMSG me :\x01VERSION\x01",
            ":bob!b@h NOTICE me :\x01VERSION x\x01",
            ":srv 332 me #chan :the topic",
            ":srv 324 me #chan +nt",
        ] {
            assert_eq!(records(&h.feed(Some(bi), line)), [], "{line}");
        }
    }

    #[test]
    fn own_messages_are_recorded_even_without_echo() {
        let mut h = Harness::new();
        h.in_channel();
        // A line without events right before must not be taken for ours.
        h.feed(None, "PING :x");
        h.net.conn.command(ClientCommand::Privmsg {
            target: b"#chan".to_vec(),
            text: "hi all".into(),
        });
        let recs = records(&h.drain(None));
        assert_eq!(recs.len(), 1, "{recs:?}");
        let (target, query, raw) = &recs[0];
        assert_eq!((target.as_str(), *query), ("#chan", false));
        assert!(raw.ends_with("PRIVMSG #chan :hi all"), "{raw}");
        let msg = Message::parse(raw.as_bytes()).unwrap();
        assert!(h.net.same_name(msg.source.unwrap().nick(), b"me"));
    }

    #[test]
    fn own_messages_wait_for_their_echo() {
        let mut h = Harness::new();
        h.feed(
            None,
            ":srv CAP * LS :batch echo-message labeled-response
             :srv CAP me ACK :batch echo-message labeled-response",
        );
        let bi = h.in_channel();
        let say = |h: &mut Harness, text: &str| {
            h.net.conn.command(ClientCommand::Privmsg {
                target: b"#chan".to_vec(),
                text: text.into(),
            });
            h.drain(Some(bi))
        };
        // Shown at once, waiting; logged only once confirmed.
        let actions = say(&mut h, "hi all");
        let pushed: Vec<&Line> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Push { line, .. } => Some(line),
                _ => None,
            })
            .collect();
        assert_eq!(pushed.len(), 1);
        assert_eq!(
            (pushed[0].echo, pushed[0].delivery),
            (Some(1), Delivery::Pending)
        );
        assert_eq!(records(&actions), []);
        // The echo settles it, and the echo is what's logged.
        let actions = h.feed(
            Some(bi),
            "@label=sanirc-1;msgid=m1;time=2027-01-15T08:00:00.000Z :me!u@h PRIVMSG #chan :hi all",
        );
        let time: jiff::Timestamp = "2027-01-15T08:00:00Z".parse().unwrap();
        assert!(actions.iter().any(|a| matches!(
            a,
            Action::Settle { echo: 1, delivery: Delivery::Sent, time: Some(t) } if *t == time
        )));
        let recs = records(&actions);
        assert_eq!(recs.len(), 1, "{recs:?}");
        assert!(recs[0].2.contains("msgid=m1"), "{recs:?}");
        assert!(!actions.iter().any(|a| matches!(a, Action::Push { .. })));
        // Refused: red, and not logged.
        say(&mut h, "again");
        let actions = h.feed(
            Some(bi),
            "@label=sanirc-2 :srv 404 me #chan :Cannot send to channel",
        );
        assert!(actions.iter().any(|a| matches!(
            a,
            Action::Settle {
                echo: 2,
                delivery: Delivery::Failed,
                ..
            }
        )));
        assert_eq!(records(&actions), []);
        // Lost with the connection: dimmed, and logged as sent.
        say(&mut h, "last");
        h.net.conn.handle_closed("gone");
        let actions = h.drain(Some(bi));
        assert!(actions.iter().any(|a| matches!(
            a,
            Action::Settle {
                echo: 3,
                delivery: Delivery::Unconfirmed,
                ..
            }
        )));
        assert_eq!(records(&actions).len(), 1);
    }

    /// Replaying a stored line gives the text event shown live.
    #[test]
    fn replay_matches_live_lines() {
        let mut h = Harness::new();
        let bi = h.in_channel();
        h.feed(None, ":bob!b@h PRIVMSG me :hi");
        for line in [
            ":bob!b@h PRIVMSG #chan :hello \x02there\x02",
            ":bob!b@h PRIVMSG #chan :\x01ACTION waves\x01",
            ":bob!b@h PRIVMSG me :private",
            ":bob!b@h NOTICE #chan :to all",
            ":carol!c@h JOIN #chan",
            ":carol!c@h PART #chan :later",
            ":op!o@h MODE #chan +ov bob carol",
            ":op!o@h TOPIC #chan :new topic",
            ":op!o@h KICK #chan bob :out",
            ":dave!d@h JOIN #chan",
            ":dave!d@h NICK david",
            ":david!d@h QUIT :gone",
            ":me!u@h PART #chan",
        ] {
            let actions = h.feed(Some(bi), line);
            let Some(Action::Record { raw, .. }) =
                actions.iter().find(|a| matches!(a, Action::Record { .. }))
            else {
                panic!("not recorded: {line}");
            };
            let live = pushes(&actions)[0].1.clone();
            let msg = Message::parse(raw).unwrap();
            let replayed = crate::replay::text_event(&msg, b"me", &h.net);
            assert_eq!(replayed, Some(live), "{line}");
        }
    }
}
