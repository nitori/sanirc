use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use jiff::Timestamp;
use sanirc_proto::isupport::ModeKind;
use sanirc_proto::mode::{parse_channel_modes, parse_user_modes};
use sanirc_proto::numeric::*;
use sanirc_proto::split::{LINE_LIMIT, split_text, text_budget};
use sanirc_proto::{Command, IrcKey, LineBuffer, Message, ModeChange, Source, StsPolicy, ctcp};

use crate::command::ClientCommand;
use crate::config::{ConnectionConfig, SaslMechanism, Security};
use crate::ctcp::{FloodGuard, Verdict};
use crate::decode::Decoder;
use crate::echo::{self, EchoKind, Echoes, Expired};
use crate::event::{Event, MessageEvent, MessageKind};
use crate::notify::{self, Notify};
use crate::redact::Redactor;
#[cfg(test)]
use crate::redact::redact;
use crate::sasl;
use crate::state::{Channel, Member, State};
use crate::throttle::Throttle;

/// Conservative size assumptions for our own prefix when it is not known yet.
const ASSUMED_USER_LEN: usize = 10;
const ASSUMED_HOST_LEN: usize = 63;
/// Keep CAP REQ / JOIN lists well below the line limit.
const LIST_LINE_BUDGET: usize = 400;
/// Give up on automatic nick fallbacks after this many extra attempts.
const MAX_NICK_FALLBACKS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Registering,
    Registered,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaslState {
    /// Not started (or not configured).
    Idle,
    /// `AUTHENTICATE <mechanism>` sent; waiting for the server.
    Started,
    Succeeded,
    Failed,
}

#[derive(Debug, Default)]
struct CapState {
    /// CAP LS entries accumulated across multi-line replies.
    ls_names: Vec<String>,
    /// Outstanding CAP REQ lines.
    pending: Vec<Vec<String>>,
    /// `CAP END` sent (or negotiation otherwise over).
    ended: bool,
}

/// One IRC connection, from transport-connected to closed.
///
/// Drive it with the `handle_*` methods and drain [`poll_transmit`](Self::poll_transmit),
/// [`poll_event`](Self::poll_event) and [`poll_timeout`](Self::poll_timeout) afterwards.
#[derive(Debug)]
pub struct Connection {
    config: ConnectionConfig,
    state: State,
    phase: Phase,
    /// How the transport is secured; known from `handle_connected`.
    security: Security,
    lines: LineBuffer,
    /// Lines to send, with the pending echo id of our messages.
    priority: VecDeque<(Vec<u8>, Option<u64>)>,
    queue: VecDeque<(Vec<u8>, Option<u64>)>,
    /// Our messages waiting for their echo (`echo-message`).
    echoes: Echoes,
    events: VecDeque<Event>,
    throttle: Option<Throttle>,
    decoder: Decoder,
    last_recv: Instant,
    next_lag_check: Option<Instant>,
    lag_probe: Option<(String, Instant)>,
    lag_seq: u64,
    cap: CapState,
    nick_attempt: usize,
    welcomed: bool,
    quit_requested: bool,
    /// The server's reason from `465 ERR_YOUREBANNEDCREEP`, for `Disconnected`.
    banned: Option<String>,
    names_in_progress: HashSet<IrcKey>,
    sasl: SaslState,
    /// Keys used when joining channels, for rejoining after a reconnect.
    join_keys: HashMap<IrcKey, Vec<u8>>,
    /// Hides passwords in the raw lines this connection reports.
    redactor: Redactor,
    /// When to send the NickServ IDENTIFY: armed at registration, pushed back
    /// by every line from NickServ (see [`NICKSERV_QUIET`]).
    identify_due: Option<Instant>,
    /// Registered with `hold_autojoin`: the auto-join waits for
    /// [`ClientCommand::Autojoin`].
    autojoin_held: bool,
    /// The notify list: MONITOR or ISON polling.
    notify: Notify,
    /// Notices CTCP floods.
    ctcp_flood: FloodGuard,
}

/// IDENTIFY goes out once NickServ has been quiet this long. Sent before
/// NickServ has announced the nick as protected, some services accept the
/// password but enforce the nick anyway a minute later.
const NICKSERV_QUIET: std::time::Duration = std::time::Duration::from_millis(1500);
/// ... or this long after registration if NickServ says nothing at all.
const NICKSERV_FALLBACK: std::time::Duration = std::time::Duration::from_secs(10);

impl Connection {
    pub fn new(config: ConnectionConfig, now: Instant) -> Self {
        let notify = Notify::new(config.notify.clone());
        let throttle = config.throttle.map(|t| Throttle::new(t, now));
        let decoder = Decoder::new(config.fallback_encoding);
        let state = State {
            nick: config.nick.as_bytes().to_vec(),
            ..State::default()
        };
        let sasl_password = config.sasl.as_ref().and_then(|s| match &s.mechanism {
            SaslMechanism::Plain { password, .. } => Some(password.clone()),
            SaslMechanism::External => None,
        });
        let redactor = Redactor::new(
            [
                config.password.clone(),
                sasl_password,
                config.nickserv.as_ref().map(|n| n.password.clone()),
                config.oper.as_ref().map(|o| o.password.clone()),
            ]
            .into_iter()
            .flatten(),
        );
        Self {
            config,
            state,
            phase: Phase::Idle,
            security: Security::Plaintext,
            lines: LineBuffer::new(),
            priority: VecDeque::new(),
            queue: VecDeque::new(),
            echoes: Echoes::default(),
            events: VecDeque::new(),
            throttle,
            decoder,
            last_recv: now,
            next_lag_check: None,
            lag_probe: None,
            lag_seq: 0,
            cap: CapState::default(),
            nick_attempt: 0,
            welcomed: false,
            quit_requested: false,
            banned: None,
            names_in_progress: HashSet::new(),
            sasl: SaslState::Idle,
            join_keys: HashMap::new(),
            redactor,
            ctcp_flood: FloodGuard::default(),
            identify_due: None,
            autojoin_held: false,
            notify,
        }
    }

    /// `line` with this connection's passwords hidden (configured ones, and
    /// those seen so far), for anything written to disk.
    pub fn redact(&self, line: &[u8]) -> Vec<u8> {
        self.redactor.redact(line)
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Change how CTCP requests are answered, effective at once.
    pub fn set_ctcp(&mut self, ctcp: crate::CtcpConfig) {
        self.config.ctcp = ctcp;
    }

    pub fn config(&self) -> &ConnectionConfig {
        &self.config
    }

    pub fn decoder(&self) -> &Decoder {
        &self.decoder
    }

    /// Decode bytes from this connection using its encoding policy.
    pub fn decode<'a>(&self, bytes: &'a [u8]) -> Cow<'a, str> {
        self.decoder.decode(bytes)
    }

    pub fn is_closed(&self) -> bool {
        self.phase == Phase::Closed
    }

    fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Registering | Phase::Registered)
    }

    // ---------------------------------------------------------------- inputs

    /// The transport is up: start registration. `security` says how it is
    /// secured, which decides how an STS policy is handled.
    pub fn handle_connected(&mut self, now: Instant, security: Security) {
        if self.phase != Phase::Idle {
            return;
        }
        self.phase = Phase::Registering;
        self.security = security;
        self.last_recv = now;
        self.enqueue(Message::new("CAP", ["LS", "302"]), false);
        if let Some(pass) = self.config.password.clone() {
            self.enqueue(Message::new("PASS", [pass]), false);
        }
        let nick = self.config.nick.clone();
        self.state.nick = nick.as_bytes().to_vec();
        self.enqueue(Message::new("NICK", [nick]), false);
        let user = Message::new(
            "USER",
            [
                self.config.username.clone(),
                "0".into(),
                "*".into(),
                self.config.realname.clone(),
            ],
        );
        self.enqueue(user, false);
    }

    /// Bytes received from the transport.
    pub fn handle_bytes(&mut self, data: &[u8], now: Instant) {
        if !self.is_open() {
            return;
        }
        self.last_recv = now;
        self.lines.push(data);
        while let Some(line) = self.lines.next_line() {
            let shown = self.redactor.incoming(&line);
            self.events.push_back(Event::RawIn(shown));
            match Message::parse(&line) {
                Ok(msg) => self.handle_message(msg, now),
                Err(e) => self
                    .events
                    .push_back(Event::Error(format!("unparseable line: {e}"))),
            }
            if !self.is_open() {
                break;
            }
        }
    }

    /// The transport closed or failed.
    pub fn handle_closed(&mut self, reason: impl Into<String>) {
        if self.phase == Phase::Closed {
            return;
        }
        self.close(reason.into());
    }

    /// Call when the deadline from [`poll_timeout`](Self::poll_timeout) is reached.
    pub fn handle_timeout(&mut self, now: Instant) {
        if !self.is_open() {
            return;
        }
        if now >= self.last_recv + self.config.ping_timeout {
            let secs = self.config.ping_timeout.as_secs();
            self.close(format!("ping timeout ({secs}s)"));
            return;
        }
        if let Some(due) = self.next_lag_check
            && now >= due
        {
            if self.lag_probe.is_none() {
                self.lag_seq += 1;
                let token = format!("sanirc-lag-{}", self.lag_seq);
                self.enqueue(Message::new("PING", [token.clone()]), true);
                self.lag_probe = Some((token, now));
            }
            self.next_lag_check = Some(now + self.config.ping_interval);
        }
        if self.identify_due.is_some_and(|due| now >= due) {
            self.identify();
        }
        for msg in self.notify.poll(now) {
            self.enqueue(msg, false);
        }
        for expired in self.echoes.expire(now) {
            self.events.push_back(match expired {
                Expired::Late(id) => Event::EchoLate { id },
                Expired::Abandoned(id) => Event::EchoAbandoned { id },
            });
        }
    }

    /// Something the user wants to do.
    pub fn command(&mut self, cmd: ClientCommand) {
        if !self.is_open() {
            self.events.push_back(Event::Error("not connected".into()));
            return;
        }
        match cmd {
            ClientCommand::Join { channel, key } => {
                if let Some(keys) = &key {
                    self.remember_keys(&channel, keys);
                }
                let mut params = vec![channel];
                params.extend(key);
                self.enqueue(Message::new("JOIN", params), false);
            }
            ClientCommand::Part { channel, reason } => {
                let mut params = vec![channel];
                params.extend(reason.map(String::into_bytes));
                self.enqueue(Message::new("PART", params), false);
            }
            ClientCommand::Privmsg { target, text } => {
                self.send_text("PRIVMSG", &target, &text, false)
            }
            ClientCommand::Notice { target, text } => {
                self.send_text("NOTICE", &target, &text, false)
            }
            ClientCommand::Action { target, text } => {
                self.send_text("PRIVMSG", &target, &text, true)
            }
            ClientCommand::Topic { channel, topic } => {
                let mut params = vec![channel];
                params.extend(topic.map(String::into_bytes));
                self.enqueue(Message::new("TOPIC", params), false);
            }
            ClientCommand::Nick(nick) => {
                if self.phase == Phase::Registering {
                    self.state.nick = nick.as_bytes().to_vec();
                }
                self.enqueue(Message::new("NICK", [nick]), false);
            }
            ClientCommand::Quit(reason) => {
                // Idempotent: e.g. the UI quits, then the driver sees the command channel close.
                if self.quit_requested {
                    return;
                }
                self.quit_requested = true;
                let params: Vec<Vec<u8>> = reason.map(String::into_bytes).into_iter().collect();
                self.enqueue(Message::new("QUIT", params), true);
            }
            ClientCommand::Autojoin => {
                if std::mem::take(&mut self.autojoin_held) {
                    self.autojoin();
                }
            }
            ClientCommand::Oper => match &self.config.oper {
                Some(oper) => {
                    let msg = Message::new("OPER", [oper.name.clone(), oper.password.clone()]);
                    self.enqueue(msg, false);
                }
                None => self
                    .events
                    .push_back(Event::Error("no operator login configured".into())),
            },
            ClientCommand::Typing { target, state } => {
                if self.state.has_cap("message-tags") && self.phase == Phase::Registered {
                    let mut msg = Message::new("TAGMSG", [target]);
                    msg.tags.insert("+typing", Some(state.value().to_string()));
                    self.enqueue(msg, false);
                }
            }
            ClientCommand::NotifyAdd(nick) => {
                let cm = self.state.casemapping();
                for msg in self.notify.add(&nick, cm, Instant::now()) {
                    self.enqueue(msg, false);
                }
            }
            ClientCommand::NotifyRemove(nick) => {
                let cm = self.state.casemapping();
                for msg in self.notify.remove(&nick, cm) {
                    self.enqueue(msg, false);
                }
            }
            ClientCommand::Raw(line) => self.send_raw(&line, None),
            ClientCommand::Request { line, id } => self.send_raw(&line, Some(id)),
        }
    }

    /// A line the user typed; labeled as request `request` if the server
    /// can answer with labels.
    fn send_raw(&mut self, line: &[u8], request: Option<u64>) {
        if line.iter().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
            self.events
                .push_back(Event::Error("raw line contains CR, LF or NUL".into()));
            return;
        }
        match Message::parse(line) {
            Ok(mut msg) => {
                if msg.command.is("QUIT") {
                    self.quit_requested = true;
                }
                if let Some(id) = request.filter(|_| self.state.has_cap("labeled-response")) {
                    msg.tags.insert("label", Some(echo::request_label(id)));
                }
                self.enqueue(msg, false)
            }
            Err(e) => self
                .events
                .push_back(Event::Error(format!("invalid raw line: {e}"))),
        }
    }

    // --------------------------------------------------------------- outputs

    /// Next line to write to the transport, respecting the throttle.
    pub fn poll_transmit(&mut self, now: Instant) -> Option<Vec<u8>> {
        let (bytes, echo) = if let Some(b) = self.priority.pop_front() {
            b
        } else if !self.queue.is_empty() && self.throttle.as_ref().is_none_or(|t| t.can_send(now)) {
            self.queue.pop_front()?
        } else {
            return None;
        };
        if let Some(id) = echo {
            self.echoes.sent(id, now);
        }
        // Registration (CAP, NICK, USER, AUTHENTICATE, …) doesn't count: the
        // burst is still there for the autojoin after the welcome.
        if self.welcomed
            && let Some(t) = &mut self.throttle
        {
            t.consume(now);
        }
        let shown = self.redactor.outgoing(&bytes);
        self.events.push_back(Event::RawOut(shown));
        Some(bytes)
    }

    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// When [`handle_timeout`](Self::handle_timeout) should be called next.
    pub fn poll_timeout(&self) -> Option<Instant> {
        if !self.is_open() {
            return None;
        }
        let mut deadline = self.last_recv + self.config.ping_timeout;
        for t in [
            self.next_lag_check,
            self.identify_due,
            self.echoes.deadline(),
            self.notify.deadline(),
        ]
        .into_iter()
        .flatten()
        {
            deadline = deadline.min(t);
        }
        if !self.queue.is_empty()
            && let Some(ready) = self.throttle.as_ref().and_then(Throttle::ready_at)
        {
            deadline = deadline.min(ready);
        }
        Some(deadline)
    }

    // ------------------------------------------------------------- internals

    /// Queue a line. `priority` lines (PONG, QUIT) skip the throttle; so does
    /// everything before the welcome: registration is a handful of lines that
    /// servers expect at once, and waiting on them (SASL takes several round
    /// trips) only delays the connection.
    fn enqueue(&mut self, msg: Message, priority: bool) {
        self.enqueue_echo(msg, priority, None);
    }

    /// [`enqueue`](Self::enqueue) for a message of ours waiting for echo `id`.
    fn enqueue_echo(&mut self, msg: Message, priority: bool, echo: Option<u64>) {
        let priority = priority || !self.welcomed;
        match msg.encode() {
            Ok(bytes) if priority => self.priority.push_back((bytes, echo)),
            Ok(bytes) => self.queue.push_back((bytes, echo)),
            Err(e) => self
                .events
                .push_back(Event::Error(format!("cannot send {}: {e}", msg.command))),
        }
    }

    /// The channels we are in, with their keys if known (from `+k` or from our
    /// own JOIN), sorted by name. Feed it to the next connection's auto-join.
    pub fn rejoin_list(&self) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        let mut channels: Vec<_> = self
            .state
            .channels
            .iter()
            .map(|(key, c)| {
                let chan_key = c.modes.get(&b'k').cloned().flatten();
                let key = chan_key.or_else(|| self.join_keys.get(key).cloned());
                (c.name.clone(), key)
            })
            .collect();
        channels.sort();
        channels
    }

    fn close(&mut self, reason: String) {
        let channels = self.rejoin_list();
        self.phase = Phase::Closed;
        self.priority.clear();
        self.queue.clear();
        self.notify.stop();
        for id in self.echoes.close() {
            self.events.push_back(Event::EchoAbandoned { id });
        }
        self.state.registered = false;
        self.state.channels.clear();
        self.state.prune_all_users();
        self.events.push_back(Event::Disconnected {
            reason,
            requested: self.quit_requested,
            banned: self.banned.take(),
            channels,
        });
    }

    fn emit_text(&mut self, msg: Message) {
        self.events.push_back(Event::ServerText(msg));
    }

    fn own_source(&self) -> Source {
        let mut raw = self.state.nick.clone();
        if let Some(u) = self.state.user(&self.state.nick)
            && let (Some(user), Some(host)) = (&u.user, &u.host)
        {
            raw.push(b'!');
            raw.extend_from_slice(user);
            raw.push(b'@');
            raw.extend_from_slice(host);
        }
        Source::new(raw)
    }

    /// Our own `user@host` from a `nick!user@host` the server tells us
    /// (`001`, `900`), so line splitting knows our prefix before any JOIN.
    fn learn_own_mask(&mut self, mask: &[u8]) {
        let src = Source::new(mask);
        let (Some(user), Some(host)) = (src.user(), src.host()) else {
            return;
        };
        if user.is_empty() || host.is_empty() || !self.state.is_me(src.nick()) {
            return;
        }
        let (user, host) = (user.to_vec(), host.to_vec());
        let nick = self.state.nick.clone();
        let me = self.state.user_entry(&nick);
        me.user = Some(user);
        me.host = Some(host);
    }

    fn own_prefix_len(&self) -> usize {
        let src = self.own_source();
        match (src.user(), src.host()) {
            (Some(_), Some(_)) => src.raw().len(),
            _ => self.state.nick.len() + 2 + ASSUMED_USER_LEN + ASSUMED_HOST_LEN,
        }
    }

    fn send_text(&mut self, command: &str, target: &[u8], text: &str, action: bool) {
        if target.is_empty() {
            self.events.push_back(Event::Error("no target".into()));
            return;
        }
        let line_limit = self.state.isupport.linelen().unwrap_or(LINE_LIMIT);
        let mut budget = text_budget(command, target, self.own_prefix_len(), line_limit);
        if action {
            budget = budget.saturating_sub(b"\x01ACTION \x01".len());
        }
        let source = self.own_source();
        // With echo-message the server sends each line back: shown now, it
        // waits for that echo (labeled, if the server can).
        let echo = self.state.has_cap("echo-message");
        let labeled = echo && self.state.has_cap("labeled-response");
        let (kind, echo_kind) = match (action, command) {
            (true, _) => (MessageKind::Action, EchoKind::Action),
            (false, "NOTICE") => (MessageKind::Notice, EchoKind::Notice),
            _ => (MessageKind::Privmsg, EchoKind::Privmsg),
        };
        for line in text.split(['\r', '\n']).filter(|l| !l.is_empty()) {
            for chunk in split_text(line.as_bytes(), budget) {
                let payload = if action {
                    ctcp::encode("ACTION", chunk)
                } else {
                    chunk.to_vec()
                };
                let mut msg = Message::new(command, [target.to_vec(), payload]);
                let pending = echo.then(|| {
                    self.echoes
                        .add(self.state.key(target), echo_kind, chunk.to_vec())
                });
                if let Some(id) = pending.filter(|_| labeled) {
                    msg.tags.insert("label", Some(echo::label(id)));
                }
                self.enqueue_echo(msg, false, pending);
                self.events.push_back(Event::Message(MessageEvent {
                    kind: kind.clone(),
                    source: Some(source.clone()),
                    target: target.to_vec(),
                    text: chunk.to_vec(),
                    tags: Default::default(),
                    time: None,
                    from_self: true,
                    pending,
                }));
            }
        }
    }

    fn handle_message(&mut self, mut msg: Message, now: Instant) {
        // NickServ is still talking (e.g. "This nickname is registered and
        // protected"): identify once it's done.
        if self.identify_due.is_some()
            && (msg.command.is("NOTICE") || msg.command.is("PRIVMSG"))
            && msg
                .source
                .as_ref()
                .is_some_and(|s| s.nick().eq_ignore_ascii_case(b"NickServ"))
        {
            self.identify_due = Some(now + NICKSERV_QUIET);
        }
        // labeled-response: lines in a labeled batch carry its label, so the
        // application sees it on every line; a request is done after its
        // unbatched reply, its batch's end, or an ACK.
        let closing = msg
            .command
            .is("BATCH")
            .then(|| self.echoes.closing_label(&msg))
            .flatten();
        if msg.command.is("BATCH") {
            self.echoes.batch(&msg);
        }
        if !msg.tags.contains("label")
            && let Some(label) = self.echoes.batch_label(&msg)
        {
            msg.tags.insert("label", Some(label));
        }
        let opens_batch =
            msg.command.is("BATCH") && msg.param(0).is_some_and(|r| r.starts_with(b"+"));
        let request_done = match closing {
            Some(label) => echo::request_id(&label),
            None if !opens_batch && !msg.tags.contains("batch") => {
                msg.tags.get("label").and_then(echo::request_id)
            }
            None => None,
        };
        // account-tag: the sender's account, without account-notify or WHOIS.
        if let (Some(source), Some(account)) = (msg.source.as_ref(), msg.tags.get("account"))
            && self.state.user(source.nick()).is_some()
        {
            self.state.user_entry(source.nick()).account = Some(account.as_bytes().to_vec());
        }
        // An answer to one of our pending messages (labeled-response)?
        let answering = self.echoes.answering(&msg);
        if let Command::Numeric(n) = msg.command
            && (400..600).contains(&n)
        {
            self.refused(n, &msg, answering);
        }
        match &msg.command {
            Command::Numeric(n) => self.handle_numeric(*n, msg, now),
            Command::Verb(verb) => match verb.as_str() {
                "PING" => self.enqueue(Message::new("PONG", msg.params), true),
                "PONG" => {
                    if let Some((token, sent)) = &self.lag_probe
                        && msg.params.last().map(Vec::as_slice) == Some(token.as_bytes())
                    {
                        let rtt = now.saturating_duration_since(*sent);
                        self.lag_probe = None;
                        self.events.push_back(Event::Lag(rtt));
                    }
                }
                "CAP" => self.handle_cap(&msg),
                "AUTHENTICATE" => self.handle_authenticate(&msg),
                "PRIVMSG" | "NOTICE" => self.handle_privmsg(msg, answering, now),
                // labeled-response: nothing came back for a labeled command.
                // For a message of ours, not even the echo: refused.
                "ACK" => {
                    if let Some(id) = answering
                        && self.echoes.failed(id)
                    {
                        self.events.push_back(Event::EchoFailed {
                            id,
                            reason: "not delivered".into(),
                        });
                    }
                }
                "JOIN" => self.handle_join(msg),
                "PART" => self.handle_part(msg),
                "KICK" => self.handle_kick(msg),
                "QUIT" => self.handle_quit(msg),
                "NICK" => self.handle_nick(msg),
                "TOPIC" => self.handle_topic(msg),
                "MODE" => self.handle_mode(msg),
                "AWAY" | "ACCOUNT" | "CHGHOST" => self.handle_user_update(msg),
                "TAGMSG" => self.handle_tagmsg(msg),
                "SETNAME" => self.handle_setname(msg),
                "INVITE" => self.handle_invite(msg),
                // Batches are not interpreted yet; their content is handled line by line.
                "BATCH" => {}
                _ => self.emit_text(msg),
            },
        }
        if let Some(id) = request_done {
            self.events.push_back(Event::RequestDone { id });
        }
    }

    /// An error numeric: if it answers a pending message of ours (by label;
    /// without labels, an error naming a target we are waiting on), that
    /// message was refused.
    fn refused(&mut self, n: u16, msg: &Message, answering: Option<u64>) {
        let id = match answering {
            Some(id) => self.echoes.failed(id).then_some(id),
            // With labels, every pending message is labeled: an unlabeled
            // error isn't about them.
            None if self.state.has_cap("labeled-response") => None,
            None => match n {
                ERR_NOSUCHNICK | ERR_NOSUCHCHANNEL | ERR_CANNOTSENDTOCHAN => {
                    let target = self.state.key(param(msg, 1));
                    self.echoes.failed_for(&target)
                }
                _ => None,
            },
        };
        if let Some(id) = id {
            let reason = msg
                .params
                .last()
                .map(|p| self.decode(p).into_owned())
                .unwrap_or_default();
            self.events.push_back(Event::EchoFailed { id, reason });
        }
    }

    // ------------------------------------------------------------------ CAP

    fn handle_cap(&mut self, msg: &Message) {
        let sub = msg
            .param(1)
            .map(|s| String::from_utf8_lossy(s).to_ascii_uppercase())
            .unwrap_or_default();
        // Multi-line replies: `CAP * LS * :caps…`
        let (more, list) = if msg.params.len() >= 4 && msg.param(2) == Some(b"*") {
            (true, msg.param(3).unwrap_or_default())
        } else {
            (false, msg.param(2).unwrap_or_default())
        };
        let entries: Vec<String> = String::from_utf8_lossy(list)
            .split(' ')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();

        match sub.as_str() {
            "LS" => {
                for e in entries {
                    let (name, value) = split_cap(&e);
                    self.state.offered_caps.insert(name.clone(), value);
                    self.cap.ls_names.push(name);
                }
                if more {
                    return;
                }
                let offered = std::mem::take(&mut self.cap.ls_names);
                if offered.iter().any(|c| c == "sts") && self.apply_sts() {
                    return;
                }
                let mut wanted = self.wanted_from(&offered);
                if self.phase == Phase::Registering && !self.cap.ended {
                    let mut failure = None;
                    if self.sasl == SaslState::Idle
                        && let Some(cfg) = &self.config.sasl
                    {
                        let name = cfg.mechanism.name();
                        match self.state.offered_caps.get("sasl") {
                            None => failure = Some("the server does not offer SASL".to_string()),
                            Some(Some(mechs))
                                if !mechs.split(',').any(|m| m.eq_ignore_ascii_case(name)) =>
                            {
                                failure = Some(format!(
                                    "the server does not support SASL {name} (offers {mechs})"
                                ));
                            }
                            _ if !self.state.has_cap("sasl") => wanted.push("sasl".into()),
                            _ => {}
                        }
                    }
                    // Request first, so a SASL failure cannot end negotiation early.
                    if !wanted.is_empty() {
                        self.request_caps(wanted);
                    }
                    match failure {
                        Some(reason) => self.sasl_failed(reason),
                        None => self.maybe_end_cap(),
                    }
                }
            }
            "ACK" => {
                for e in &entries {
                    match e.strip_prefix('-') {
                        Some(name) => self.state.caps.remove(name),
                        None => self.state.caps.insert(split_cap(e).0),
                    };
                }
                self.resolve_pending(&entries);
                self.emit_caps();
                self.maybe_end_cap();
            }
            "NAK" => {
                self.resolve_pending(&entries);
                // The whole line was rejected; retry each cap on its own.
                if entries.len() > 1 {
                    for e in entries {
                        self.request_caps(vec![e]);
                    }
                }
                self.maybe_end_cap();
            }
            "NEW" => {
                let mut names = Vec::new();
                for e in entries {
                    let (name, value) = split_cap(&e);
                    self.state.offered_caps.insert(name.clone(), value);
                    names.push(name);
                }
                if names.iter().any(|c| c == "sts") && self.apply_sts() {
                    return;
                }
                let wanted = self.wanted_from(&names);
                if !wanted.is_empty() {
                    self.request_caps(wanted);
                }
            }
            "DEL" => {
                // `sts` cannot be withdrawn this way (only by `duration=0`);
                // forgetting the offer is harmless since it is never requested.
                for e in entries {
                    let name = split_cap(&e).0;
                    self.state.caps.remove(&name);
                    self.state.offered_caps.remove(&name);
                }
                self.emit_caps();
            }
            _ => {}
        }
    }

    /// Act on the offered `sts` capability (never requested, only read).
    /// Returns `true` if the connection was closed for an upgrade to TLS.
    fn apply_sts(&mut self) -> bool {
        let Some(Some(value)) = self.state.offered_caps.get("sts") else {
            return false;
        };
        let policy = StsPolicy::parse(value);
        match self.security {
            // Only the upgrade policy counts here; a duration is ignored.
            Security::Plaintext => {
                let Some(port) = policy.port else {
                    return false;
                };
                self.events.push_back(Event::StsUpgrade { port });
                // Requested: a driver that knows nothing about STS must not
                // simply reconnect in plaintext.
                self.quit_requested = true;
                self.close(format!(
                    "the server requires TLS (STS), reconnecting securely on port {port}"
                ));
                true
            }
            Security::Tls => {
                if let Some(duration) = policy.duration {
                    self.events.push_back(Event::StsPolicy { duration });
                }
                false
            }
            // Already encrypted, so no upgrade, but not verified, so no policy.
            Security::TlsUnverified => false,
        }
    }

    fn wanted_from(&self, offered: &[String]) -> Vec<String> {
        self.config
            .wanted_caps
            .iter()
            .filter(|w| offered.contains(w) && !self.state.caps.contains(*w))
            .cloned()
            .collect()
    }

    fn request_caps(&mut self, caps: Vec<String>) {
        let mut line: Vec<String> = Vec::new();
        let mut len = 0;
        for cap in caps {
            if !line.is_empty() && len + cap.len() + 1 > LIST_LINE_BUDGET {
                self.send_cap_req(std::mem::take(&mut line));
                len = 0;
            }
            len += cap.len() + 1;
            line.push(cap);
        }
        if !line.is_empty() {
            self.send_cap_req(line);
        }
    }

    fn send_cap_req(&mut self, caps: Vec<String>) {
        self.enqueue(
            Message::new("CAP", ["REQ".to_string(), caps.join(" ")]),
            false,
        );
        self.cap.pending.push(caps);
    }

    fn resolve_pending(&mut self, entries: &[String]) {
        let mut names: Vec<&str> = entries.iter().map(|e| e.trim_start_matches('-')).collect();
        names.sort_unstable();
        let pos = self.cap.pending.iter().position(|p| {
            let mut p: Vec<&str> = p.iter().map(String::as_str).collect();
            p.sort_unstable();
            p == names
        });
        match pos {
            Some(i) => {
                self.cap.pending.remove(i);
            }
            None if !self.cap.pending.is_empty() => {
                self.cap.pending.remove(0);
            }
            None => {}
        }
    }

    fn maybe_end_cap(&mut self) {
        if self.phase != Phase::Registering || self.cap.ended || !self.cap.pending.is_empty() {
            return;
        }
        if self.config.sasl.is_some() && self.sasl == SaslState::Idle {
            if self.state.has_cap("sasl") {
                return self.start_sasl();
            }
            self.sasl_failed("the server rejected the sasl capability".into());
        }
        if self.sasl != SaslState::Started && !self.cap.ended {
            self.end_cap();
        }
    }

    // ----------------------------------------------------------------- SASL

    fn start_sasl(&mut self) {
        let Some(cfg) = &self.config.sasl else { return };
        let name = cfg.mechanism.name();
        self.sasl = SaslState::Started;
        self.enqueue(Message::new("AUTHENTICATE", [name]), false);
    }

    fn handle_authenticate(&mut self, msg: &Message) {
        if self.sasl != SaslState::Started || msg.param(0) != Some(b"+") {
            return;
        }
        let Some(cfg) = &self.config.sasl else { return };
        let response = sasl::initial_response(&cfg.mechanism);
        for chunk in response {
            self.enqueue(Message::new("AUTHENTICATE", [chunk]), false);
        }
    }

    fn sasl_succeeded(&mut self) {
        if self.sasl == SaslState::Succeeded {
            return;
        }
        self.sasl = SaslState::Succeeded;
        self.events.push_back(Event::SaslSucceeded);
        self.maybe_end_cap();
    }

    /// Give up on SASL: continue unauthenticated, or quit if it is required.
    fn sasl_failed(&mut self, reason: String) {
        if matches!(self.sasl, SaslState::Failed | SaslState::Succeeded) {
            return;
        }
        self.sasl = SaslState::Failed;
        self.events.push_back(Event::SaslFailed {
            reason: reason.clone(),
        });
        if self.config.sasl.as_ref().is_some_and(|c| c.required) {
            // Reconnecting would not help, so this counts as a requested quit.
            self.cap.ended = true;
            self.quit_requested = true;
            let quit = Message::new("QUIT", [format!("SASL authentication failed: {reason}")]);
            self.enqueue(quit, true);
        } else {
            self.maybe_end_cap();
        }
    }

    fn end_cap(&mut self) {
        self.cap.ended = true;
        self.enqueue(Message::new("CAP", ["END"]), false);
    }

    fn emit_caps(&mut self) {
        let enabled = self.state.caps.iter().cloned().collect();
        self.events.push_back(Event::Caps { enabled });
    }

    // ------------------------------------------------------------- numerics

    fn handle_numeric(&mut self, n: u16, msg: Message, now: Instant) {
        match n {
            RPL_WELCOME => {
                if let Some(nick) = msg.param(0) {
                    self.state.nick = nick.to_vec();
                }
                // "Welcome to … nick!user@host": our host, before any JOIN.
                if let Some(mask) = msg
                    .params
                    .last()
                    .and_then(|text| text.rsplit(|&b| b == b' ').next())
                {
                    self.learn_own_mask(mask);
                }
                if self.config.sasl.is_some()
                    && matches!(self.sasl, SaslState::Idle | SaslState::Started)
                {
                    self.sasl_failed("registration finished without SASL".into());
                }
                self.welcomed = true;
                self.cap.ended = true;
                self.next_lag_check = Some(now + self.config.ping_interval);
                self.emit_text(msg);
            }
            RPL_ISUPPORT => {
                let old = self.state.casemapping();
                self.state.isupport.apply_params(&msg.params);
                self.decoder.set_utf8_only(self.state.isupport.utf8only());
                if self.state.casemapping() != old {
                    self.state.rekey();
                }
                self.emit_text(msg);
            }
            RPL_ENDOFMOTD | ERR_NOMOTD => {
                self.emit_text(msg);
                if self.phase == Phase::Registering {
                    self.on_registered(now);
                }
            }
            ERR_NICKNAMEINUSE | ERR_ERRONEUSNICKNAME | ERR_NICKCOLLISION | ERR_UNAVAILRESOURCE => {
                self.emit_text(msg);
                if self.phase == Phase::Registering && !self.welcomed {
                    self.try_next_nick();
                }
            }
            RPL_SASLSUCCESS | ERR_SASLALREADY => {
                self.emit_text(msg);
                self.sasl_succeeded();
            }
            ERR_YOUREBANNEDCREEP => {
                // The server closes the link next; trying again won't help.
                let reason = msg
                    .params
                    .last()
                    .filter(|_| msg.params.len() > 1)
                    .map(|p| self.decode(p).into_owned())
                    .unwrap_or_else(|| "banned".into());
                self.banned = Some(reason);
                self.emit_text(msg);
            }
            ERR_NICKLOCKED | ERR_SASLFAIL | ERR_SASLTOOLONG | ERR_SASLABORTED => {
                let reason = msg
                    .params
                    .last()
                    .map(|p| self.decode(p).into_owned())
                    .unwrap_or_else(|| format!("error {n}"));
                self.emit_text(msg);
                if self.sasl == SaslState::Started {
                    self.sasl_failed(reason);
                }
            }
            RPL_TOPIC => {
                let chan = param(&msg, 1).to_vec();
                let topic = param(&msg, 2).to_vec();
                if let Some(c) = self.state.channel_mut(&chan) {
                    c.topic = Some(topic.clone());
                }
                self.events.push_back(Event::Topic {
                    channel: chan,
                    topic,
                    by: None,
                    changed: false,
                });
            }
            RPL_NOTOPIC => {
                if let Some(c) = self.state.channel_mut(param(&msg, 1)) {
                    c.topic = None;
                }
                self.emit_text(msg);
            }
            RPL_TOPICWHOTIME => {
                let chan = param(&msg, 1).to_vec();
                let setter = param(&msg, 2).to_vec();
                let time = std::str::from_utf8(param(&msg, 3))
                    .ok()
                    .and_then(|s| s.parse::<i64>().ok())
                    .and_then(|s| Timestamp::from_second(s).ok());
                if let Some(c) = self.state.channel_mut(&chan) {
                    c.topic_setter = Some(setter.clone());
                    c.topic_time = time;
                }
                self.events.push_back(Event::TopicWhoTime {
                    channel: chan,
                    setter,
                    time,
                });
            }
            RPL_NAMREPLY => self.handle_names(msg),
            RPL_ENDOFNAMES => {
                let chan = param(&msg, 1).to_vec();
                let key = self.state.key(&chan);
                if self.names_in_progress.remove(&key) {
                    self.state.prune_all_users();
                    self.events.push_back(Event::Names { channel: chan });
                } else {
                    self.emit_text(msg);
                }
            }
            RPL_CHANNELMODEIS => {
                let chan = param(&msg, 1).to_vec();
                let changes = parse_channel_modes(
                    param(&msg, 2),
                    msg.params.get(3..).unwrap_or_default(),
                    self.state.isupport.chanmodes(),
                    self.state.isupport.prefix(),
                );
                if let Some(c) = self.state.channel_mut(&chan) {
                    c.modes.clear();
                }
                self.apply_channel_modes(&chan, &changes);
                self.events.push_back(Event::Mode {
                    target: chan,
                    source: None,
                    changes,
                });
            }
            // The user modes the server has, for offering only those.
            RPL_MYINFO => {
                self.state.server_user_modes = param(&msg, 3).iter().copied().collect();
                self.emit_text(msg);
            }
            RPL_LOGGEDIN => {
                self.learn_own_mask(param(&msg, 1));
                self.emit_text(msg);
            }
            // Our host changed (a cloak); also said when it was set at
            // registration.
            RPL_VISIBLEHOST => {
                let host = param(&msg, 1).to_vec();
                if !host.is_empty() {
                    let nick = self.state.nick.clone();
                    self.state.user_entry(&nick).host = Some(host);
                }
                self.emit_text(msg);
            }
            RPL_UMODEIS => {
                self.state.user_modes.clear();
                for c in parse_user_modes(param(&msg, 1)) {
                    if c.set {
                        self.state.user_modes.insert(c.mode);
                    }
                }
                self.emit_text(msg);
            }
            // The notify list. Shown as text too when they answer a
            // command the user typed (labeled, e.g. MONITOR S).
            RPL_MONONLINE | RPL_MONOFFLINE => {
                let cm = self.state.casemapping();
                let changes = self
                    .notify
                    .monitored(param(&msg, 1), n == RPL_MONONLINE, cm);
                self.notify_changes(changes);
                if msg.tags.contains("label") {
                    self.emit_text(msg);
                }
            }
            RPL_ISON => {
                let cm = self.state.casemapping();
                match self.notify.ison(param(&msg, 1), cm) {
                    Some(changes) => self.notify_changes(changes),
                    None => self.emit_text(msg),
                }
            }
            _ => self.emit_text(msg),
        }
    }

    fn notify_changes(&mut self, changes: Vec<notify::Change>) {
        for c in changes {
            self.events.push_back(Event::Notify {
                nick: c.nick,
                userhost: c.userhost,
                online: c.online,
                initial: c.initial,
            });
        }
    }

    fn on_registered(&mut self, now: Instant) {
        self.phase = Phase::Registered;
        self.state.registered = true;
        self.cap.ended = true;
        self.events.push_back(Event::Registered {
            nick: self.state.nick.clone(),
        });
        // IDENTIFY follows once NickServ has had its say (see
        // `NICKSERV_QUIET`). Joining doesn't wait for it: services don't
        // reliably confirm a login; SASL logs in during registration instead.
        if self.config.nickserv.is_some() {
            self.identify_due = Some(now + NICKSERV_FALLBACK);
        }
        // The user modes first (a server ignores those set already), then
        // the channels, unless the application runs its connect commands
        // in between (`ClientCommand::Autojoin`).
        if let Some(modes) = self.config.user_modes.clone().filter(|m| !m.is_empty()) {
            let nick = self.state.nick.clone();
            self.enqueue(Message::new("MODE", [nick, modes.into_bytes()]), false);
        }
        if self.config.hold_autojoin {
            self.autojoin_held = true;
        } else {
            self.autojoin();
        }
        let monitor = self
            .state
            .isupport
            .has_monitor()
            .then(|| self.state.isupport.monitor_limit());
        for msg in self.notify.start(monitor, now) {
            self.enqueue(msg, false);
        }
    }

    fn identify(&mut self) {
        self.identify_due = None;
        if let Some(ns) = &self.config.nickserv {
            let on_account_nick = ns.account.as_deref().is_none_or(|account| {
                self.state
                    .casemapping()
                    .eq(account.as_bytes(), &self.state.nick)
            });
            let text = ns.identify(on_account_nick);
            self.enqueue(
                Message::new("PRIVMSG", ["NickServ".to_string(), text]),
                false,
            );
        }
    }

    fn autojoin(&mut self) {
        let mut entries = self.config.autojoin.clone();
        for (chan, key) in &entries {
            if let Some(key) = key {
                self.remember_keys(chan, key);
            }
        }
        // Keyed channels first so keys line up positionally.
        entries.sort_by_key(|(_, key)| key.is_none());
        let mut chans: Vec<Vec<u8>> = Vec::new();
        let mut keys: Vec<Vec<u8>> = Vec::new();
        let mut len = 0;
        for (chan, key) in entries {
            let add = chan.len() + key.as_ref().map_or(0, |k| k.len() + 1) + 1;
            if !chans.is_empty() && len + add > LIST_LINE_BUDGET {
                self.send_join(&mut chans, &mut keys);
                len = 0;
            }
            len += add;
            chans.push(chan);
            keys.extend(key);
        }
        if !chans.is_empty() {
            self.send_join(&mut chans, &mut keys);
        }
    }

    fn send_join(&mut self, chans: &mut Vec<Vec<u8>>, keys: &mut Vec<Vec<u8>>) {
        let mut params = vec![chans.join(&b","[..])];
        if !keys.is_empty() {
            params.push(keys.join(&b","[..]));
        }
        chans.clear();
        keys.clear();
        self.enqueue(Message::new("JOIN", params), false);
    }

    /// Pair a comma-separated channel list with its comma-separated keys.
    fn remember_keys(&mut self, channels: &[u8], keys: &[u8]) {
        let chans = channels.split(|&b| b == b',');
        let keys = keys.split(|&b| b == b',');
        for (chan, key) in chans.zip(keys) {
            if !chan.is_empty() && !key.is_empty() {
                let k = self.state.key(chan);
                self.join_keys.insert(k, key.to_vec());
            }
        }
    }

    fn try_next_nick(&mut self) {
        self.nick_attempt += 1;
        let mut candidates = vec![self.config.nick.clone()];
        candidates.extend(self.config.alt_nicks.iter().cloned());
        let next = if self.nick_attempt < candidates.len() {
            candidates[self.nick_attempt].clone()
        } else {
            let k = self.nick_attempt - candidates.len() + 1;
            if k > MAX_NICK_FALLBACKS {
                self.events.push_back(Event::Error(
                    "no usable nickname; use /nick to pick one".into(),
                ));
                return;
            }
            fallback_nick(&self.config.nick, k, self.state.isupport.nicklen())
        };
        self.state.nick = next.as_bytes().to_vec();
        self.enqueue(Message::new("NICK", [next]), false);
    }

    fn handle_names(&mut self, msg: Message) {
        // `<client> <symbol> <channel> :<names>`; some servers omit the symbol.
        let (chan, names) = if msg.params.len() >= 4 {
            (param(&msg, 2), param(&msg, 3))
        } else {
            (param(&msg, 1), param(&msg, 2))
        };
        let key = self.state.key(chan);
        if !self.state.channels.contains_key(&key) {
            self.emit_text(msg);
            return;
        }
        let refresh = self.names_in_progress.insert(key.clone());
        let prefix = self.state.isupport.prefix().clone();
        let mut entries = Vec::new();
        for entry in names.split(|&b| b == b' ').filter(|e| !e.is_empty()) {
            let (modes, rest) = prefix.strip(entry);
            entries.push((modes, Source::new(rest)));
        }
        if refresh && let Some(c) = self.state.channels.get_mut(&key) {
            c.members.clear();
        }
        for (modes, src) in entries {
            let nick_key = self.state.key(src.nick());
            if let Some(c) = self.state.channels.get_mut(&key) {
                c.members.insert(nick_key, Member { modes });
            }
            let u = self.state.user_entry(src.nick());
            if let Some(user) = src.user() {
                u.user = Some(user.to_vec());
            }
            if let Some(host) = src.host() {
                u.host = Some(host.to_vec());
            }
        }
    }

    // --------------------------------------------------------------- verbs

    /// `answering`: the pending message of ours its label names.
    fn handle_privmsg(&mut self, msg: Message, answering: Option<u64>, now: Instant) {
        let is_notice = msg.command.is("NOTICE");
        let target = param(&msg, 0).to_vec();
        let text = param(&msg, 1);
        let (kind, body) = match ctcp::parse(text) {
            Some(c) if !is_notice && c.is("ACTION") => (MessageKind::Action, c.params),
            Some(c) if !is_notice => (
                MessageKind::Ctcp {
                    command: c.command.to_ascii_uppercase(),
                },
                c.params,
            ),
            Some(c) => (
                MessageKind::CtcpReply {
                    command: c.command.to_ascii_uppercase(),
                },
                c.params,
            ),
            None if is_notice => (MessageKind::Notice, text),
            None => (MessageKind::Privmsg, text),
        };
        let body = body.to_vec();
        let from_self = msg
            .source
            .as_ref()
            .is_some_and(|s| self.state.is_me(s.nick()));
        let time = msg
            .tags
            .get("time")
            .and_then(|t| t.parse::<Timestamp>().ok());
        // The echo of a message we showed already: it's confirmed.
        let echo_kind = match kind {
            MessageKind::Privmsg => Some(EchoKind::Privmsg),
            MessageKind::Notice => Some(EchoKind::Notice),
            MessageKind::Action => Some(EchoKind::Action),
            _ => None,
        };
        if from_self
            && let Some(echo_kind) = echo_kind
            && let Some(id) =
                self.echoes
                    .echoed(answering, &self.state.key(&target), echo_kind, &body)
        {
            let msgid = msg.tags.get("msgid").map(str::to_string);
            self.events.push_back(Event::Echo { id, time, msgid });
            return;
        }
        if let MessageKind::Ctcp { command } = &kind
            && !from_self
        {
            self.answer_ctcp(msg.source.as_ref(), command, &body, now);
        }
        // The echo of a CTCP reply of ours (an automatic answer, or
        // `/nctcp`): nothing new to show.
        if from_self && matches!(kind, MessageKind::CtcpReply { .. }) {
            return;
        }
        self.events.push_back(Event::Message(MessageEvent {
            kind,
            source: msg.source,
            target,
            text: body,
            tags: msg.tags,
            time,
            from_self,
            pending: None,
        }));
    }

    /// Answer a CTCP request from a user (to us or a channel) with a NOTICE,
    /// through the normal send queue, unless it floods.
    fn answer_ctcp(
        &mut self,
        source: Option<&Source>,
        command: &[u8],
        params: &[u8],
        now: Instant,
    ) {
        let Some(src) = source.filter(|s| !s.is_server() && !s.nick().is_empty()) else {
            return;
        };
        if self.phase != Phase::Registered {
            return;
        }
        match self.ctcp_flood.check(&self.config.ctcp, now) {
            Verdict::Answer => {}
            Verdict::Flooded => {
                let pause = self.config.ctcp.flood_window;
                self.events.push_back(Event::CtcpFlood { pause });
                return;
            }
            Verdict::Quiet => return,
        }
        let Some(reply) = self.config.ctcp.reply(command, params) else {
            return;
        };
        let command = String::from_utf8_lossy(command);
        let text = ctcp::encode(&command, &reply);
        let msg = Message::new("NOTICE", [src.nick().to_vec(), text]);
        self.enqueue(msg, false);
    }

    fn handle_join(&mut self, msg: Message) {
        let Some(src) = msg.source.clone() else {
            return self.emit_text(msg);
        };
        let chan = param(&msg, 0).to_vec();
        let extended = self.state.has_cap("extended-join") && msg.params.len() >= 3;
        let account = extended
            .then(|| param(&msg, 1))
            .filter(|a| *a != b"*")
            .map(<[u8]>::to_vec);
        let realname = extended.then(|| param(&msg, 2).to_vec());
        let nick = src.nick().to_vec();
        let is_self = self.state.is_me(&nick);

        let chan_key = self.state.key(&chan);
        if is_self {
            self.state.channels.insert(
                chan_key.clone(),
                Channel {
                    name: chan.clone(),
                    ..Channel::default()
                },
            );
        }
        let nick_key = self.state.key(&nick);
        if let Some(c) = self.state.channels.get_mut(&chan_key) {
            c.members.insert(nick_key, Member::default());
            let u = self.state.user_entry(&nick);
            u.user = src.user().map(<[u8]>::to_vec);
            u.host = src.host().map(<[u8]>::to_vec);
            if extended {
                u.account = account.clone();
                u.realname = realname.clone();
            }
        }
        self.events.push_back(Event::Joined {
            channel: chan,
            source: src,
            account,
            realname,
            is_self,
        });
    }

    fn remove_member(&mut self, chan: &[u8], nick: &[u8]) {
        if self.state.is_me(nick) {
            let key = self.state.key(chan);
            self.state.channels.remove(&key);
            self.names_in_progress.remove(&key);
            self.state.prune_all_users();
        } else {
            let nick_key = self.state.key(nick);
            if let Some(c) = self.state.channel_mut(chan) {
                c.members.remove(&nick_key);
            }
            self.state.prune_user(nick);
        }
    }

    fn handle_part(&mut self, msg: Message) {
        let Some(src) = msg.source.clone() else {
            return self.emit_text(msg);
        };
        let chan = param(&msg, 0).to_vec();
        let reason = msg.param(1).map(<[u8]>::to_vec);
        let is_self = self.state.is_me(src.nick());
        self.remove_member(&chan, src.nick());
        self.events.push_back(Event::Parted {
            channel: chan,
            source: src,
            reason,
            is_self,
        });
    }

    fn handle_kick(&mut self, msg: Message) {
        let chan = param(&msg, 0).to_vec();
        let target = param(&msg, 1).to_vec();
        let reason = msg.param(2).map(<[u8]>::to_vec);
        let is_self = self.state.is_me(&target);
        self.remove_member(&chan, &target);
        self.events.push_back(Event::Kicked {
            channel: chan,
            by: msg.source,
            target,
            reason,
            is_self,
        });
    }

    fn handle_quit(&mut self, msg: Message) {
        let Some(src) = msg.source.clone() else {
            return self.emit_text(msg);
        };
        let channels = self.state.channels_of(src.nick());
        let key = self.state.key(src.nick());
        for c in self.state.channels.values_mut() {
            c.members.remove(&key);
        }
        self.state.prune_user(src.nick());
        self.events.push_back(Event::Quit {
            source: src,
            reason: msg.param(0).map(<[u8]>::to_vec),
            channels,
        });
    }

    fn handle_nick(&mut self, msg: Message) {
        let Some(src) = msg.source.clone() else {
            return self.emit_text(msg);
        };
        let old = src.nick().to_vec();
        let new = param(&msg, 0).to_vec();
        let is_self = self.state.is_me(&old);
        let channels = self.state.channels_of(&old);
        let old_key = self.state.key(&old);
        let new_key = self.state.key(&new);
        if let Some(mut u) = self.state.users.remove(&old_key) {
            u.nick = new.clone();
            self.state.users.insert(new_key.clone(), u);
        }
        for c in self.state.channels.values_mut() {
            if let Some(m) = c.members.remove(&old_key) {
                c.members.insert(new_key.clone(), m);
            }
        }
        if is_self {
            self.state.nick = new.clone();
        }
        self.events.push_back(Event::NickChanged {
            old,
            new,
            is_self,
            channels,
        });
    }

    fn handle_topic(&mut self, msg: Message) {
        let chan = param(&msg, 0).to_vec();
        let topic = param(&msg, 1).to_vec();
        let by = msg.source.as_ref().map(|s| s.nick().to_vec());
        let time = msg
            .tags
            .get("time")
            .and_then(|t| t.parse::<Timestamp>().ok());
        if let Some(c) = self.state.channel_mut(&chan) {
            c.topic = Some(topic.clone());
            c.topic_setter = by.clone();
            c.topic_time = time;
        }
        self.events.push_back(Event::Topic {
            channel: chan,
            topic,
            by,
            changed: true,
        });
    }

    fn handle_mode(&mut self, msg: Message) {
        let target = param(&msg, 0).to_vec();
        let modestr = param(&msg, 1);
        let changes = if self.state.isupport.is_channel(&target) {
            let changes = parse_channel_modes(
                modestr,
                msg.params.get(2..).unwrap_or_default(),
                self.state.isupport.chanmodes(),
                self.state.isupport.prefix(),
            );
            self.apply_channel_modes(&target, &changes);
            changes
        } else {
            let changes = parse_user_modes(modestr);
            if self.state.is_me(&target) {
                for c in &changes {
                    if c.set {
                        self.state.user_modes.insert(c.mode);
                    } else {
                        self.state.user_modes.remove(&c.mode);
                    }
                }
            }
            changes
        };
        self.events.push_back(Event::Mode {
            target,
            source: msg.source,
            changes,
        });
    }

    fn apply_channel_modes(&mut self, chan: &[u8], changes: &[ModeChange]) {
        let prefix = self.state.isupport.prefix().clone();
        let chanmodes = self.state.isupport.chanmodes().clone();
        let cm = self.state.casemapping();
        let Some(c) = self.state.channel_mut(chan) else {
            return;
        };
        for ch in changes {
            if prefix.is_prefix_mode(ch.mode) {
                let Some(nick) = &ch.arg else { continue };
                if let Some(m) = c.members.get_mut(&cm.key(nick)) {
                    if ch.set {
                        prefix.insert_sorted(&mut m.modes, ch.mode);
                    } else {
                        m.modes.retain(|&x| x != ch.mode);
                    }
                }
                continue;
            }
            match chanmodes.kind(ch.mode) {
                Some(ModeKind::List) => {}
                _ if ch.set => {
                    c.modes.insert(ch.mode, ch.arg.clone());
                }
                _ => {
                    c.modes.remove(&ch.mode);
                }
            }
        }
    }

    /// Only `+typing` means something to us; other TAGMSGs are dropped.
    fn handle_tagmsg(&mut self, msg: Message) {
        let (Some(source), Some(state)) = (
            msg.source.clone(),
            msg.tags.get("+typing").and_then(crate::Typing::from_value),
        ) else {
            return;
        };
        if self.state.is_me(source.nick()) {
            return;
        }
        self.events.push_back(Event::Typing {
            source,
            target: param(&msg, 0).to_vec(),
            state,
        });
    }

    fn handle_setname(&mut self, msg: Message) {
        let Some(source) = msg.source.clone() else {
            return self.emit_text(msg);
        };
        let realname = param(&msg, 0).to_vec();
        if self.state.user(source.nick()).is_some() {
            self.state.user_entry(source.nick()).realname = Some(realname.clone());
        }
        self.events
            .push_back(Event::RealnameChanged { source, realname });
    }

    fn handle_invite(&mut self, msg: Message) {
        let Some(source) = msg.source.clone() else {
            return self.emit_text(msg);
        };
        self.events.push_back(Event::Invited {
            source,
            target: param(&msg, 0).to_vec(),
            channel: param(&msg, 1).to_vec(),
        });
    }

    fn handle_user_update(&mut self, msg: Message) {
        let Some(src) = msg.source.clone() else {
            return self.emit_text(msg);
        };
        let known = self.state.user(src.nick()).is_some();
        let event = if msg.command.is("AWAY") {
            let message = msg.param(0).map(<[u8]>::to_vec);
            if known {
                self.state.user_entry(src.nick()).away = message.clone();
            }
            Event::Away {
                source: src,
                message,
            }
        } else if msg.command.is("ACCOUNT") {
            let account = msg.param(0).filter(|a| *a != b"*").map(<[u8]>::to_vec);
            if known {
                self.state.user_entry(src.nick()).account = account.clone();
            }
            Event::Account {
                source: src,
                account,
            }
        } else {
            let user = param(&msg, 0).to_vec();
            let host = param(&msg, 1).to_vec();
            if known {
                let u = self.state.user_entry(src.nick());
                u.user = Some(user.clone());
                u.host = Some(host.clone());
            }
            Event::HostChanged {
                source: src,
                user,
                host,
            }
        };
        self.events.push_back(event);
    }
}

fn param(msg: &Message, i: usize) -> &[u8] {
    msg.param(i).unwrap_or_default()
}

fn split_cap(entry: &str) -> (String, Option<String>) {
    match entry.split_once('=') {
        Some((n, v)) => (n.to_string(), Some(v.to_string())),
        None => (entry.to_string(), None),
    }
}

fn fallback_nick(base: &str, k: usize, nicklen: Option<usize>) -> String {
    let suffix = match k {
        1 => "_".to_string(),
        2 => "__".to_string(),
        _ => k.to_string(),
    };
    let mut base = base.to_string();
    if let Some(max) = nicklen {
        while !base.is_empty() && base.len() + suffix.len() > max {
            base.pop();
        }
    }
    base + &suffix
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines sent after registering with `nickserv` and one auto-join channel.
    /// A connection registered with `account` for NickServ and one auto-join
    /// channel, and the lines it sent once registered.
    fn registered_with_nickserv(account: Option<&str>, now: Instant) -> (Connection, Vec<String>) {
        let mut cfg = ConnectionConfig::new("me");
        cfg.throttle = None;
        cfg.nickserv = Some(crate::config::NickServConfig {
            account: account.map(Into::into),
            password: "pw".into(),
        });
        cfg.autojoin = vec![(b"#chan".to_vec(), None)];
        let mut c = Connection::new(cfg, now);
        c.handle_connected(now, Security::Tls);
        while c.poll_transmit(now).is_some() {}
        c.handle_bytes(b":srv 001 me :Welcome\r\n:srv 376 me :End of MOTD\r\n", now);
        let sent = sent(&mut c, now);
        (c, sent)
    }

    fn sent(c: &mut Connection, now: Instant) -> Vec<String> {
        std::iter::from_fn(|| c.poll_transmit(now))
            .map(|b| String::from_utf8(b).unwrap().trim_end().to_string())
            .collect()
    }

    #[test]
    fn the_oper_password_is_hidden_in_the_raw_log() {
        let t0 = Instant::now();
        let mut cfg = ConnectionConfig::new("me");
        cfg.throttle = None;
        cfg.oper = Some(crate::config::OperConfig {
            name: "admin".into(),
            password: "s3cretpw".into(),
        });
        let mut c = Connection::new(cfg, t0);
        c.handle_connected(t0, Security::Tls);
        while c.poll_transmit(t0).is_some() {}
        c.handle_bytes(b":srv 001 me :hi\r\n:srv 376 me :end\r\n", t0);
        c.handle_bytes(b":srv NOTICE me :you said s3cretpw?\r\n", t0);
        c.command(ClientCommand::Oper);
        while c.poll_transmit(t0).is_some() {}
        let raw: Vec<String> = std::iter::from_fn(|| c.poll_event())
            .filter_map(|e| match e {
                Event::RawIn(b) | Event::RawOut(b) => Some(String::from_utf8(b).unwrap()),
                _ => None,
            })
            .collect();
        assert!(
            raw.contains(&":srv NOTICE me :you said ****?".to_string()),
            "{raw:?}"
        );
        assert!(raw.contains(&"OPER admin ****".to_string()), "{raw:?}");
        assert!(!raw.iter().any(|l| l.contains("s3cretpw")), "{raw:?}");
    }

    #[test]
    fn plain_identify_on_the_accounts_own_nick() {
        // Connected as `me`, the account is `ME`: the same nick, so the plain
        // form, which euIRC's services need to stop enforcing the nick.
        let t0 = Instant::now();
        let (mut c, _) = registered_with_nickserv(Some("ME"), t0);
        c.handle_timeout(t0 + NICKSERV_FALLBACK);
        assert_eq!(
            sent(&mut c, t0 + NICKSERV_FALLBACK),
            ["PRIVMSG NickServ :IDENTIFY pw"]
        );
    }

    #[test]
    fn identifies_once_nickserv_is_done_talking() {
        let t0 = Instant::now();
        let (mut c, out) = registered_with_nickserv(Some("acct"), t0);
        // Joining doesn't wait; IDENTIFY does.
        assert_eq!(out, ["JOIN #chan"]);
        // NickServ announces the nick as protected, a moment later.
        let t1 = t0 + std::time::Duration::from_millis(130);
        c.handle_bytes(
            b":NickServ!s@x NOTICE me :This nickname is registered and protected.\r\n\
              :NickServ!s@x NOTICE me :If you do not change within one minute, I will change your nick.\r\n",
            t1,
        );
        assert_eq!(c.poll_timeout(), Some(t1 + NICKSERV_QUIET));
        // Others talking don't delay it.
        c.handle_bytes(
            b":Global!s@x NOTICE me :Logon news\r\n",
            t1 + NICKSERV_QUIET / 2,
        );
        c.handle_timeout(t1 + NICKSERV_QUIET / 2);
        assert!(sent(&mut c, t1).is_empty());
        c.handle_timeout(t1 + NICKSERV_QUIET);
        let at = t1 + NICKSERV_QUIET;
        assert_eq!(sent(&mut c, at), ["PRIVMSG NickServ :IDENTIFY acct pw"]);
        // Once only, whatever NickServ says next.
        c.handle_bytes(b":NickServ!s@x NOTICE me :Password accepted\r\n", at);
        c.handle_timeout(at + NICKSERV_FALLBACK);
        assert!(sent(&mut c, at + NICKSERV_FALLBACK).is_empty());

        assert_eq!(
            redact(b"PRIVMSG NickServ :IDENTIFY acct pw"),
            b"PRIVMSG NickServ :IDENTIFY ****".to_vec()
        );
    }

    #[test]
    fn identifies_anyway_when_nickserv_stays_silent() {
        let t0 = Instant::now();
        let (mut c, out) = registered_with_nickserv(None, t0);
        assert_eq!(out, ["JOIN #chan"]);
        assert_eq!(c.poll_timeout(), Some(t0 + NICKSERV_FALLBACK));
        c.handle_timeout(t0 + NICKSERV_FALLBACK);
        assert_eq!(
            sent(&mut c, t0 + NICKSERV_FALLBACK),
            ["PRIVMSG NickServ :IDENTIFY pw"]
        );
    }

    #[test]
    fn fallback_nicks() {
        assert_eq!(fallback_nick("alice", 1, None), "alice_");
        assert_eq!(fallback_nick("alice", 2, None), "alice__");
        assert_eq!(fallback_nick("alice", 3, None), "alice3");
        assert_eq!(fallback_nick("alice", 1, Some(5)), "alic_");
    }

    #[test]
    fn raw_lines_hide_configured_and_announced_passwords() {
        let now = Instant::now();
        let mut cfg = ConnectionConfig::new("me");
        cfg.throttle = None;
        cfg.password = Some("serverpass".into());
        let mut c = Connection::new(cfg, now);
        c.handle_connected(now, Security::Tls);
        c.handle_bytes(
            b":NickServ!s@x NOTICE me :Your password is Zq9wert - remember it.\r\n",
            now,
        );
        let raw: Vec<String> = std::iter::from_fn(|| c.poll_event())
            .filter_map(|e| match e {
                Event::RawIn(b) => Some(String::from_utf8(b).unwrap()),
                _ => None,
            })
            .collect();
        assert_eq!(
            raw,
            [":NickServ!s@x NOTICE me :Your password is **** - remember it."]
        );
        // Both are hidden in whatever is logged later, e.g. a mistyped message.
        assert_eq!(
            c.redact(b"PRIVMSG #chan :Zq9wert serverpass"),
            b"PRIVMSG #chan :**** ****".to_vec()
        );
    }
}
