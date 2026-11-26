//! The main window: buffer list, scrollback, user list and input line.

use std::ops::Range;
use std::time::Instant;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontStyle, FontWeight,
    Hsla, KeyBinding, SharedString, StrikethroughStyle, StyledText, TextRun, UnderlineStyle,
    Window, actions, div, list, prelude::*, px, uniform_list,
};
use sanirc_client::proto::formatting::{self, Color};
use sanirc_client::proto::{Command, Message};
use sanirc_client::{
    ClientCommand, Connection, ConnectionConfig, Event, MessageEvent, MessageKind,
};
use sanirc_net::{NetConfig, TlsMode, TransportEvent};

use crate::buffer::{Activity, Buffer, BufferKind, Line, LineKind};
use crate::input::{self, TextInput};
use crate::network::Network;
use crate::theme;

actions!(
    sanirc,
    [
        Submit,
        HistoryPrev,
        HistoryNext,
        Complete,
        NextBuffer,
        PrevBuffer,
        Quit
    ]
);

const COMMANDS: &[&str] = &[
    "clear", "close", "help", "join", "me", "msg", "nick", "notice", "part", "query", "quit",
    "quote", "raw", "server", "topic",
];
const HISTORY_MAX: usize = 500;

pub fn bind_keys(cx: &mut App) {
    let ti = Some("TextInput");
    let ws = Some("Workspace");
    cx.bind_keys([
        KeyBinding::new("backspace", input::Backspace, ti),
        KeyBinding::new("delete", input::Delete, ti),
        KeyBinding::new("left", input::Left, ti),
        KeyBinding::new("right", input::Right, ti),
        KeyBinding::new("shift-left", input::SelectLeft, ti),
        KeyBinding::new("shift-right", input::SelectRight, ti),
        KeyBinding::new("secondary-a", input::SelectAll, ti),
        KeyBinding::new("secondary-v", input::Paste, ti),
        KeyBinding::new("secondary-c", input::Copy, ti),
        KeyBinding::new("secondary-x", input::Cut, ti),
        KeyBinding::new("home", input::Home, ti),
        KeyBinding::new("end", input::End, ti),
        KeyBinding::new("enter", Submit, ws),
        KeyBinding::new("up", HistoryPrev, ws),
        KeyBinding::new("down", HistoryNext, ws),
        KeyBinding::new("tab", Complete, ws),
        KeyBinding::new("ctrl-pagedown", NextBuffer, ws),
        KeyBinding::new("ctrl-pageup", PrevBuffer, ws),
        KeyBinding::new("alt-down", NextBuffer, ws),
        KeyBinding::new("alt-up", PrevBuffer, ws),
        KeyBinding::new("secondary-q", Quit, None),
    ]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Status,
    Buffer { net: u64, target: Vec<u8> },
}

struct Completion {
    before: String,
    after: String,
    suffix: &'static str,
    candidates: Vec<String>,
    index: usize,
    /// Input text right after the last completion, to detect repeated Tab.
    result: String,
}

pub struct Workspace {
    focus_handle: FocusHandle,
    input: Entity<TextInput>,
    status: Buffer,
    networks: Vec<Network>,
    selected: Selection,
    next_id: u64,
    default_nick: String,
    history: Vec<String>,
    history_pos: Option<usize>,
    history_draft: String,
    completion: Option<Completion>,
    /// User list of the current channel, rebuilt on render.
    userlist: Vec<(SharedString, Hsla)>,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Type a message or /command", cx));
        let nick = default_nick();
        let mut status = Buffer::new(BufferKind::Status, Vec::new(), "sanirc");
        status.push(Line::event("Welcome to sanirc."), Activity::None, true);
        status.push(
            Line::event(format!(
                "Connect with /server <host> [port] [-plain] [-insecure]. Your nick is {nick} (change it with /nick)."
            )),
            Activity::None,
            true,
        );
        Self {
            focus_handle: cx.focus_handle(),
            input,
            status,
            networks: Vec::new(),
            selected: Selection::Status,
            next_id: 1,
            default_nick: nick,
            history: Vec::new(),
            history_pos: None,
            history_draft: String::new(),
            completion: None,
            userlist: Vec::new(),
        }
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.input.focus_handle(cx));
    }

    // ------------------------------------------------------------ selection

    fn net_index(&self, id: u64) -> Option<usize> {
        self.networks.iter().position(|n| n.id == id)
    }

    fn current_net(&self) -> Option<usize> {
        match &self.selected {
            Selection::Status => None,
            Selection::Buffer { net, .. } => self.net_index(*net),
        }
    }

    /// `(network index, buffer index)` of the selected buffer.
    fn current(&self) -> Option<(usize, usize)> {
        match &self.selected {
            Selection::Status => None,
            Selection::Buffer { net, target } => {
                let ni = self.net_index(*net)?;
                let bi = self.networks[ni].find(target)?;
                Some((ni, bi))
            }
        }
    }

    fn current_buffer(&self) -> &Buffer {
        match self.current() {
            Some((ni, bi)) => &self.networks[ni].buffers[bi],
            None => &self.status,
        }
    }

    fn current_buffer_mut(&mut self) -> &mut Buffer {
        match self.current() {
            Some((ni, bi)) => &mut self.networks[ni].buffers[bi],
            None => &mut self.status,
        }
    }

    /// Channel or query target of the selected buffer.
    fn current_target(&self) -> Option<(usize, Vec<u8>)> {
        let (ni, bi) = self.current()?;
        let b = &self.networks[ni].buffers[bi];
        matches!(b.kind, BufferKind::Channel | BufferKind::Query).then(|| (ni, b.target.clone()))
    }

    fn set_selection(&mut self, sel: Selection) {
        self.selected = sel;
        self.completion = None;
        self.current_buffer_mut().activity = Activity::None;
    }

    fn select(&mut self, sel: Selection, cx: &mut Context<Self>) {
        self.set_selection(sel);
        cx.notify();
    }

    fn selection_for(&self, ni: usize, bi: usize) -> Selection {
        let net = &self.networks[ni];
        Selection::Buffer {
            net: net.id,
            target: net.buffers[bi].target.clone(),
        }
    }

    fn entries(&self) -> Vec<Selection> {
        let mut v = vec![Selection::Status];
        for (ni, net) in self.networks.iter().enumerate() {
            for bi in 0..net.buffers.len() {
                v.push(self.selection_for(ni, bi));
            }
        }
        v
    }

    fn cycle(&mut self, delta: isize, cx: &mut Context<Self>) {
        let entries = self.entries();
        let cur = entries
            .iter()
            .position(|s| *s == self.selected)
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(entries.len() as isize) as usize;
        self.select(entries[next].clone(), cx);
    }

    // --------------------------------------------------------------- output

    fn push(&mut self, ni: usize, bi: usize, line: Line, level: Activity) {
        let visible = self.current() == Some((ni, bi));
        self.networks[ni].buffers[bi].push(line, level, visible);
    }

    fn push_current(&mut self, line: Line) {
        match self.current() {
            Some((ni, bi)) => self.push(ni, bi, line, Activity::Events),
            None => self.status.push(line, Activity::None, true),
        }
    }

    /// The selected buffer if it belongs to network `ni`, else its server buffer.
    fn current_or_server(&self, ni: usize) -> usize {
        match self.current() {
            Some((cn, bi)) if cn == ni => bi,
            _ => 0,
        }
    }

    // ----------------------------------------------------------- connection

    fn connect(&mut self, host: String, port: Option<u16>, tls: TlsMode, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        let net_cfg = NetConfig::new(host.clone(), port, tls);
        let conn = Connection::new(
            ConnectionConfig::new(self.default_nick.clone()),
            Instant::now(),
        );
        let mut network = Network::new(id, host.clone(), conn);
        let note = match tls {
            TlsMode::Off => "plain text, not encrypted",
            TlsMode::Verified => "TLS",
            TlsMode::Insecure => "TLS, certificate NOT verified",
        };
        network.buffers[0].push(
            Line::event(format!("Connecting to {host}:{} ({note})…", net_cfg.port)),
            Activity::None,
            true,
        );
        self.networks.push(network);
        let ni = self.networks.len() - 1;
        let sel = self.selection_for(ni, 0);
        self.set_selection(sel);

        let (out_tx, out_rx) = async_channel::unbounded::<Vec<u8>>();
        let (in_tx, in_rx) = async_channel::unbounded::<TransportEvent>();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let connect_cfg = net_cfg.clone();
            let result = bg
                .spawn(async move { sanirc_net::connect(&connect_cfg).await })
                .await;
            match result {
                Ok(transport) => {
                    bg.spawn(sanirc_net::pump(transport, in_tx, out_rx))
                        .detach();
                    if this
                        .update(cx, |ws, cx| ws.on_connected(id, out_tx, cx))
                        .is_err()
                    {
                        return;
                    }
                    while let Ok(ev) = in_rx.recv().await {
                        if this
                            .update(cx, |ws, cx| ws.on_transport(id, ev, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                Err(e) => {
                    let _ = this.update(cx, |ws, cx| ws.on_connect_failed(id, e.to_string(), cx));
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn on_connected(
        &mut self,
        id: u64,
        out: async_channel::Sender<Vec<u8>>,
        cx: &mut Context<Self>,
    ) {
        let Some(ni) = self.net_index(id) else { return };
        self.networks[ni].out = Some(out);
        self.push(ni, 0, Line::event("Connected."), Activity::Events);
        self.networks[ni].conn.handle_connected(Instant::now());
        self.drive(ni, cx);
    }

    fn on_transport(&mut self, id: u64, ev: TransportEvent, cx: &mut Context<Self>) {
        let Some(ni) = self.net_index(id) else { return };
        let conn = &mut self.networks[ni].conn;
        match ev {
            TransportEvent::Data(bytes) => conn.handle_bytes(&bytes, Instant::now()),
            TransportEvent::Closed(err) => {
                conn.handle_closed(err.unwrap_or_else(|| "connection closed by server".into()))
            }
        }
        self.drive(ni, cx);
    }

    fn on_connect_failed(&mut self, id: u64, err: String, cx: &mut Context<Self>) {
        let Some(ni) = self.net_index(id) else { return };
        self.push(
            ni,
            0,
            Line::error(format!("Connection failed: {err}")),
            Activity::Highlight,
        );
        cx.notify();
    }

    fn on_timer(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(ni) = self.net_index(id) else { return };
        let net = &mut self.networks[ni];
        net.timer_deadline = None;
        net.conn.handle_timeout(Instant::now());
        self.drive(ni, cx);
    }

    fn send(&mut self, ni: usize, cmd: ClientCommand, cx: &mut Context<Self>) {
        self.networks[ni].conn.command(cmd);
        self.drive(ni, cx);
    }

    /// Flush output, apply events and re-arm the timer after any input to a connection.
    fn drive(&mut self, ni: usize, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut events = Vec::new();
        {
            let net = &mut self.networks[ni];
            while let Some(bytes) = net.conn.poll_transmit(now) {
                if let Some(out) = &net.out {
                    let _ = out.try_send(bytes);
                }
            }
            while let Some(ev) = net.conn.poll_event() {
                events.push(ev);
            }
        }
        for ev in events {
            self.apply_event(ni, ev);
        }
        self.schedule_timer(ni, cx);
        cx.notify();
    }

    fn schedule_timer(&mut self, ni: usize, cx: &mut Context<Self>) {
        let net = &mut self.networks[ni];
        let deadline = net.conn.poll_timeout();
        if deadline == net.timer_deadline {
            return;
        }
        net.timer_deadline = deadline;
        let id = net.id;
        net.timer = deadline.map(|d| {
            cx.spawn(async move |this, cx| {
                let wait = d.saturating_duration_since(Instant::now());
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |ws, cx| ws.on_timer(id, cx));
            })
        });
    }

    // --------------------------------------------------------------- events

    fn apply_event(&mut self, ni: usize, ev: Event) {
        let net = &self.networks[ni];
        let d = |b: &[u8]| net.decode(b);
        match ev {
            Event::RawIn(_) | Event::RawOut(_) | Event::Names { .. } => {}
            Event::Away { .. } | Event::Account { .. } | Event::HostChanged { .. } => {}
            Event::Registered { nick } => {
                let line = Line::event(format!("Registered as {}.", d(&nick)));
                self.push(ni, 0, line, Activity::Events);
            }
            Event::Caps { enabled } => {
                let line = Line::event(format!("Capabilities: {}", enabled.join(" ")));
                self.push(ni, 0, line, Activity::None);
            }
            Event::Message(m) => self.on_message(ni, m),
            Event::Joined {
                channel,
                source,
                is_self,
                ..
            } => {
                let host = match (source.user(), source.host()) {
                    (Some(u), Some(h)) => format!(" ({}@{})", d(u), d(h)),
                    _ => String::new(),
                };
                let text = format!("{}{host} has joined", d(source.nick()));
                let net = &mut self.networks[ni];
                let bi = net.buffer_for(BufferKind::Channel, &channel);
                if is_self {
                    net.buffers[bi].joined = true;
                    let pos = net
                        .pending_focus
                        .iter()
                        .position(|c| net.conn.state().casemapping().eq(c, &channel));
                    if let Some(pos) = pos {
                        net.pending_focus.remove(pos);
                        let sel = self.selection_for(ni, bi);
                        self.set_selection(sel);
                    }
                }
                let line = Line::new(LineKind::Event, "-->", text)
                    .colored(theme::nick_color(source.nick()));
                self.push(ni, bi, line, Activity::Events);
            }
            Event::Parted {
                channel,
                source,
                reason,
                is_self,
            } => {
                let reason = reason.map(|r| format!(" ({})", d(&r))).unwrap_or_default();
                let text = format!("{} has left{reason}", d(source.nick()));
                if let Some(bi) = net.find(&channel) {
                    if is_self {
                        self.networks[ni].buffers[bi].joined = false;
                    }
                    self.push(
                        ni,
                        bi,
                        Line::new(LineKind::Event, "<--", text),
                        Activity::Events,
                    );
                }
            }
            Event::Kicked {
                channel,
                by,
                target,
                reason,
                is_self,
            } => {
                let by = by.map(|s| d(s.nick())).unwrap_or_else(|| "server".into());
                let reason = reason.map(|r| d(&r)).unwrap_or_default();
                let text = format!("{} was kicked by {by} ({reason})", d(&target));
                if let Some(bi) = net.find(&channel) {
                    if is_self {
                        self.networks[ni].buffers[bi].joined = false;
                    }
                    let level = if is_self {
                        Activity::Highlight
                    } else {
                        Activity::Events
                    };
                    self.push(ni, bi, Line::new(LineKind::Event, "<--", text), level);
                }
            }
            Event::Quit {
                source,
                reason,
                channels,
            } => {
                let reason = reason.map(|r| d(&r)).unwrap_or_default();
                let text = format!("{} has quit ({reason})", d(source.nick()));
                let mut targets: Vec<usize> = channels.iter().filter_map(|c| net.find(c)).collect();
                targets.extend(net.find(source.nick()));
                for bi in targets {
                    self.push(
                        ni,
                        bi,
                        Line::new(LineKind::Event, "<--", text.clone()),
                        Activity::Events,
                    );
                }
            }
            Event::NickChanged {
                old,
                new,
                is_self,
                channels,
            } => {
                let text = if is_self {
                    format!("You are now known as {}", d(&new))
                } else {
                    format!("{} is now known as {}", d(&old), d(&new))
                };
                let mut targets: Vec<usize> = channels.iter().filter_map(|c| net.find(c)).collect();
                if is_self {
                    targets.push(0);
                }
                // A query with the renamed user follows the new nick.
                if let Some(qi) = net.find(&old).filter(|&i| i > 0) {
                    let title = d(&new);
                    let net_id = net.id;
                    let buf = &mut self.networks[ni].buffers[qi];
                    if buf.kind == BufferKind::Query {
                        buf.target = new.clone();
                        buf.title = title.into();
                        if let Selection::Buffer { net, target } = &mut self.selected
                            && *net == net_id
                            && *target == old
                        {
                            *target = new.clone();
                        }
                        targets.push(qi);
                    }
                }
                for bi in targets {
                    self.push(ni, bi, Line::event(text.clone()), Activity::Events);
                }
            }
            Event::Topic {
                channel,
                topic,
                by,
                changed,
            } => {
                let text = match (changed, by) {
                    (true, Some(by)) => format!("{} changed the topic to: {}", d(&by), d(&topic)),
                    _ => format!("Topic: {}", d(&topic)),
                };
                let bi = self.networks[ni].buffer_for(BufferKind::Channel, &channel);
                self.push(ni, bi, Line::event(text), Activity::Events);
            }
            Event::TopicWhoTime {
                channel,
                setter,
                time,
            } => {
                let when = time
                    .map(|t| format!(" on {}", t.strftime("%Y-%m-%d %H:%M")))
                    .unwrap_or_default();
                let text = format!("Topic set by {}{when}", d(&setter));
                if let Some(bi) = net.find(&channel) {
                    self.push(ni, bi, Line::event(text), Activity::None);
                }
            }
            Event::Mode {
                target,
                source,
                changes,
            } => {
                let who = source
                    .map(|s| d(s.nick()))
                    .unwrap_or_else(|| "Server".into());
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
                let text = format!("{who} sets mode {}", modes.join(" "));
                let bi = if net.conn.state().isupport.is_channel(&target) {
                    net.find(&target)
                } else {
                    Some(0)
                };
                if let Some(bi) = bi {
                    self.push(ni, bi, Line::event(text), Activity::Events);
                }
            }
            Event::Lag(rtt) => self.networks[ni].lag = Some(rtt),
            Event::ServerText(msg) => self.on_server_text(ni, msg),
            Event::Error(e) => {
                let bi = self.current_or_server(ni);
                self.push(ni, bi, Line::error(e), Activity::Highlight);
            }
            Event::Disconnected { reason, .. } => {
                let text = format!("Disconnected: {reason}");
                let net = &mut self.networks[ni];
                net.out = None;
                for b in &mut net.buffers {
                    b.joined = false;
                }
                for bi in 0..self.networks[ni].buffers.len() {
                    self.push(ni, bi, Line::error(text.clone()), Activity::Events);
                }
            }
        }
    }

    fn on_message(&mut self, ni: usize, m: MessageEvent) {
        let net = &self.networks[ni];
        let st = net.conn.state();
        let nick_bytes = m
            .source
            .as_ref()
            .map(|s| s.nick().to_vec())
            .unwrap_or_default();
        let nick = net.decode(&nick_bytes);
        let text = net.decode(&m.text);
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

        let bi = if is_channel {
            self.networks[ni].buffer_for(BufferKind::Channel, chan_target)
        } else if m.from_self {
            net.find(&m.target)
                .unwrap_or_else(|| self.current_or_server(ni))
        } else if from_server || !st.registered {
            0
        } else {
            match m.kind {
                MessageKind::Privmsg | MessageKind::Action => {
                    self.networks[ni].buffer_for(BufferKind::Query, &nick_bytes)
                }
                _ => net
                    .find(&nick_bytes)
                    .unwrap_or_else(|| self.current_or_server(ni)),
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
        let (line, level) = match &m.kind {
            MessageKind::Privmsg => (
                Line::new(LineKind::Message, nick, text).colored(color),
                Activity::Messages,
            ),
            MessageKind::Action => (
                Line::new(LineKind::Action, "*", format!("{nick} {text}")).colored(color),
                Activity::Messages,
            ),
            MessageKind::Notice => {
                let prefix = if nick.is_empty() {
                    "-".to_string()
                } else {
                    format!("-{nick}-")
                };
                (
                    Line::new(LineKind::Notice, prefix, text).colored(color),
                    Activity::Messages,
                )
            }
            MessageKind::Ctcp { command } => {
                let cmd = String::from_utf8_lossy(command);
                (
                    Line::event(format!("CTCP {cmd} from {nick} {text}")),
                    Activity::Events,
                )
            }
            MessageKind::CtcpReply { command } => {
                let cmd = String::from_utf8_lossy(command);
                (
                    Line::event(format!("CTCP {cmd} reply from {nick}: {text}")),
                    Activity::Events,
                )
            }
        };
        let level = if highlight {
            Activity::Highlight
        } else {
            level
        };
        self.push(ni, bi, line.at(m.time).highlighted(highlight), level);
    }

    fn on_server_text(&mut self, ni: usize, msg: Message) {
        let net = &self.networks[ni];
        let params: Vec<String> = msg.params.iter().map(|p| net.decode(p)).collect();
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
            let bi = self.current_or_server(ni);
            self.push(ni, bi, Line::error(text), Activity::Messages);
        } else {
            self.push(
                ni,
                0,
                Line::new(LineKind::Event, "-", text),
                Activity::Events,
            );
        }
    }

    // ---------------------------------------------------------------- input

    fn submit(&mut self, _: &Submit, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.input.update(cx, |i, cx| i.set_text("", cx));
        if self.history.last() != Some(&text) {
            self.history.push(text.clone());
            if self.history.len() > HISTORY_MAX {
                self.history.remove(0);
            }
        }
        self.history_pos = None;
        self.completion = None;
        self.execute(&text, cx);
        cx.notify();
    }

    fn history_prev(&mut self, _: &HistoryPrev, _window: &mut Window, cx: &mut Context<Self>) {
        if self.history.is_empty() {
            return;
        }
        let pos = match self.history_pos {
            None => {
                self.history_draft = self.input.read(cx).text().to_string();
                self.history.len() - 1
            }
            Some(p) => p.saturating_sub(1),
        };
        self.history_pos = Some(pos);
        let text = self.history[pos].clone();
        self.input.update(cx, |i, cx| i.set_text(text, cx));
    }

    fn history_next(&mut self, _: &HistoryNext, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.history_pos else { return };
        let text = if p + 1 < self.history.len() {
            self.history_pos = Some(p + 1);
            self.history[p + 1].clone()
        } else {
            self.history_pos = None;
            std::mem::take(&mut self.history_draft)
        };
        self.input.update(cx, |i, cx| i.set_text(text, cx));
    }

    fn complete(&mut self, _: &Complete, _window: &mut Window, cx: &mut Context<Self>) {
        let (text, cursor) = {
            let i = self.input.read(cx);
            (i.text().to_string(), i.cursor())
        };
        let repeat = self.completion.as_ref().is_some_and(|c| c.result == text);
        if !repeat {
            let Some(c) = self.start_completion(&text, cursor) else {
                return;
            };
            self.completion = Some(c);
        } else if let Some(c) = &mut self.completion {
            c.index = (c.index + 1) % c.candidates.len();
        }
        let Some(c) = &mut self.completion else {
            return;
        };
        let word = &c.candidates[c.index];
        let new_text = format!("{}{}{}{}", c.before, word, c.suffix, c.after);
        let new_cursor = c.before.len() + word.len() + c.suffix.len();
        c.result = new_text.clone();
        self.input
            .update(cx, |i, cx| i.set_text_with_cursor(new_text, new_cursor, cx));
    }

    fn start_completion(&self, text: &str, cursor: usize) -> Option<Completion> {
        let cursor = cursor.min(text.len());
        let word_start = text[..cursor].rfind(' ').map_or(0, |i| i + 1);
        let word = &text[word_start..cursor];
        if word.is_empty() {
            return None;
        }
        let lower = word.to_lowercase();
        let matches = |c: &str| c.to_lowercase().starts_with(&lower);
        let (mut candidates, suffix): (Vec<String>, &'static str) =
            if word_start == 0 && word.starts_with('/') {
                let c = COMMANDS
                    .iter()
                    .map(|c| format!("/{c}"))
                    .filter(|c| matches(c))
                    .collect();
                (c, " ")
            } else {
                let ni = self.current_net()?;
                let net = &self.networks[ni];
                let st = net.conn.state();
                if st.isupport.is_channel(word.as_bytes()) {
                    let c = st
                        .channels()
                        .map(|c| net.decode(&c.name))
                        .filter(|c| matches(c))
                        .collect();
                    (c, " ")
                } else {
                    let mut nicks: Vec<String> = match self.current() {
                        Some((_, bi)) if net.buffers[bi].kind == BufferKind::Channel => st
                            .members(&net.buffers[bi].target)
                            .into_iter()
                            .map(|(u, _)| net.decode(&u.nick))
                            .collect(),
                        Some((_, bi)) if net.buffers[bi].kind == BufferKind::Query => {
                            vec![net.decode(&net.buffers[bi].target)]
                        }
                        _ => Vec::new(),
                    };
                    nicks.retain(|n| matches(n));
                    (nicks, if word_start == 0 { ": " } else { " " })
                }
            };
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_by_key(|c| c.to_lowercase());
        candidates.dedup();
        Some(Completion {
            before: text[..word_start].to_string(),
            after: text[cursor..].trim_start().to_string(),
            suffix,
            candidates,
            index: 0,
            result: String::new(),
        })
    }

    // ------------------------------------------------------------- commands

    pub fn execute(&mut self, line: &str, cx: &mut Context<Self>) {
        let Some(rest) = line.strip_prefix('/') else {
            return self.say(line.to_string(), cx);
        };
        if rest.starts_with('/') {
            return self.say(rest.to_string(), cx);
        }
        let (name, args) = rest.split_once(' ').unwrap_or((rest, ""));
        let args = args.trim();
        let (arg1, tail) = args
            .split_once(' ')
            .map_or((args, ""), |(a, t)| (a, t.trim()));
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());

        match name.to_ascii_lowercase().as_str() {
            "server" | "connect" => {
                let mut tls = TlsMode::Verified;
                let mut positional = Vec::new();
                for tok in args.split_whitespace() {
                    match tok {
                        "-plain" | "-insecure-plain" | "-notls" => tls = TlsMode::Off,
                        "-insecure" => tls = TlsMode::Insecure,
                        "-tls" | "-ssl" => tls = TlsMode::Verified,
                        t => positional.push(t),
                    }
                }
                let Some(host) = positional.first() else {
                    return self.push_current(Line::error(
                        "Usage: /server <host> [port] [-plain] [-insecure]",
                    ));
                };
                let port = match positional
                    .get(1)
                    .map(|p| p.trim_start_matches('+').parse::<u16>())
                {
                    Some(Ok(p)) => Some(p),
                    Some(Err(_)) => return self.push_current(Line::error("Invalid port")),
                    None => None,
                };
                self.connect(host.to_string(), port, tls, cx);
            }
            "nick" => {
                if arg1.is_empty() {
                    return self.push_current(Line::error("Usage: /nick <nick>"));
                }
                match self.current_net() {
                    Some(ni) if !self.networks[ni].conn.is_closed() => {
                        self.send(ni, ClientCommand::Nick(arg1.into()), cx)
                    }
                    _ => {
                        self.default_nick = arg1.into();
                        self.push_current(Line::event(format!(
                            "Your nick for new connections is {arg1}."
                        )));
                    }
                }
            }
            "join" | "j" => {
                let Some(ni) = self.require_net() else { return };
                if arg1.is_empty() {
                    return self
                        .push_current(Line::error("Usage: /join <#channel>[,<#channel>] [key]"));
                }
                let net = &mut self.networks[ni];
                let chantypes = net.conn.state().isupport.chantypes().to_vec();
                let chans: Vec<String> = arg1
                    .split(',')
                    .filter(|c| !c.is_empty())
                    .map(|c| {
                        if c.bytes().next().is_some_and(|b| chantypes.contains(&b)) {
                            c.to_string()
                        } else {
                            format!("#{c}")
                        }
                    })
                    .collect();
                net.pending_focus
                    .extend(chans.iter().map(|c| c.as_bytes().to_vec()));
                let channel = chans.join(",").into_bytes();
                self.send(
                    ni,
                    ClientCommand::Join {
                        channel,
                        key: opt(tail).map(String::into_bytes),
                    },
                    cx,
                );
            }
            "part" | "leave" => {
                let Some(ni) = self.require_net() else { return };
                let is_chan = self.networks[ni]
                    .conn
                    .state()
                    .isupport
                    .is_channel(arg1.as_bytes());
                let (channel, reason) = if is_chan {
                    (arg1.as_bytes().to_vec(), opt(tail))
                } else {
                    match self.current_target() {
                        Some((_, t)) => (t, opt(args)),
                        None => {
                            return self
                                .push_current(Line::error("Usage: /part [#channel] [reason]"));
                        }
                    }
                };
                self.send(ni, ClientCommand::Part { channel, reason }, cx);
            }
            "msg" | "notice" => {
                let Some(ni) = self.require_net() else { return };
                if tail.is_empty() {
                    return self
                        .push_current(Line::error(format!("Usage: /{name} <target> <text>")));
                }
                let target = arg1.as_bytes().to_vec();
                let text = tail.to_string();
                let cmd = if name.eq_ignore_ascii_case("msg") {
                    ClientCommand::Privmsg { target, text }
                } else {
                    ClientCommand::Notice { target, text }
                };
                self.send(ni, cmd, cx);
            }
            "query" => {
                let Some(ni) = self.require_net() else { return };
                if arg1.is_empty() {
                    return self.push_current(Line::error("Usage: /query <nick> [text]"));
                }
                let bi = self.networks[ni].buffer_for(BufferKind::Query, arg1.as_bytes());
                let sel = self.selection_for(ni, bi);
                self.set_selection(sel);
                if !tail.is_empty() {
                    let cmd = ClientCommand::Privmsg {
                        target: arg1.as_bytes().to_vec(),
                        text: tail.to_string(),
                    };
                    self.send(ni, cmd, cx);
                }
            }
            "me" => match self.current_target() {
                Some((ni, target)) => self.send(
                    ni,
                    ClientCommand::Action {
                        target,
                        text: args.to_string(),
                    },
                    cx,
                ),
                None => self.push_current(Line::error("/me needs a channel or query")),
            },
            "topic" => match self.current_target() {
                Some((ni, channel)) => self.send(
                    ni,
                    ClientCommand::Topic {
                        channel,
                        topic: opt(args),
                    },
                    cx,
                ),
                None => self.push_current(Line::error("/topic needs a channel")),
            },
            "quote" | "raw" => {
                let Some(ni) = self.require_net() else { return };
                self.send(ni, ClientCommand::Raw(args.as_bytes().to_vec()), cx);
            }
            "quit" => {
                let Some(ni) = self.require_net() else { return };
                self.send(ni, ClientCommand::Quit(opt(args)), cx);
            }
            "close" => self.close_current(cx),
            "clear" => self.current_buffer_mut().clear(),
            "help" => {
                self.push_current(Line::event(format!("Commands: /{}", COMMANDS.join(" /"))));
                self.push_current(Line::event("Anything else is sent to the server as-is."));
            }
            _ => {
                let Some(ni) = self.require_net() else { return };
                self.send(ni, ClientCommand::Raw(rest.as_bytes().to_vec()), cx);
            }
        }
    }

    fn require_net(&mut self) -> Option<usize> {
        let ni = self.current_net();
        if ni.is_none() {
            self.push_current(Line::error("Not connected. Use /server <host> first."));
        }
        ni
    }

    fn say(&mut self, text: String, cx: &mut Context<Self>) {
        match self.current_target() {
            Some((ni, target)) => self.send(ni, ClientCommand::Privmsg { target, text }, cx),
            None => self.push_current(Line::error(
                "This buffer has no target. Join a channel or open a query.",
            )),
        }
    }

    fn close_current(&mut self, cx: &mut Context<Self>) {
        match self.current() {
            None => {}
            Some((ni, 0)) => {
                let net = &mut self.networks[ni];
                if !net.conn.is_closed() {
                    net.conn.command(ClientCommand::Quit(None));
                    let now = Instant::now();
                    while let Some(bytes) = net.conn.poll_transmit(now) {
                        if let Some(out) = &net.out {
                            let _ = out.try_send(bytes);
                        }
                    }
                }
                self.networks.remove(ni);
                self.set_selection(Selection::Status);
            }
            Some((ni, bi)) => {
                let buf = &self.networks[ni].buffers[bi];
                if buf.kind == BufferKind::Channel && buf.joined {
                    let channel = buf.target.clone();
                    self.send(
                        ni,
                        ClientCommand::Part {
                            channel,
                            reason: None,
                        },
                        cx,
                    );
                }
                self.networks[ni].buffers.remove(bi);
                let sel = self.selection_for(ni, bi - 1);
                self.set_selection(sel);
            }
        }
        cx.notify();
    }

    fn quit(&mut self, _: &Quit, _window: &mut Window, cx: &mut Context<Self>) {
        for ni in 0..self.networks.len() {
            if !self.networks[ni].conn.is_closed() {
                self.networks[ni].conn.command(ClientCommand::Quit(None));
                let now = Instant::now();
                let net = &mut self.networks[ni];
                while let Some(bytes) = net.conn.poll_transmit(now) {
                    if let Some(out) = &net.out {
                        let _ = out.try_send(bytes);
                    }
                }
            }
        }
        cx.quit();
    }

    // --------------------------------------------------------------- render

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut items: Vec<AnyElement> = Vec::new();
        items.push(self.sidebar_item(
            0,
            Selection::Status,
            "sanirc".into(),
            0,
            Activity::None,
            true,
            cx,
        ));
        let mut ix = 1;
        for (ni, net) in self.networks.iter().enumerate() {
            for (bi, b) in net.buffers.iter().enumerate() {
                let (label, indent, active) = if bi == 0 {
                    (net.label(), 0, !net.conn.is_closed())
                } else {
                    (b.title.clone(), 1, b.joined || b.kind == BufferKind::Query)
                };
                let sel = self.selection_for(ni, bi);
                items.push(self.sidebar_item(ix, sel, label, indent, b.activity, active, cx));
                ix += 1;
            }
        }
        div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(190.))
            .py_1()
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border())
            .overflow_y_scroll()
            .children(items)
    }

    #[allow(clippy::too_many_arguments)]
    fn sidebar_item(
        &self,
        ix: usize,
        sel: Selection,
        label: SharedString,
        indent: usize,
        activity: Activity,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = sel == self.selected;
        let color = match (selected, active, activity) {
            (true, _, _) => theme::text(),
            (_, false, _) => theme::dim(),
            (_, true, Activity::None) => theme::activity(Activity::Events),
            (_, true, a) => theme::activity(a),
        };
        div()
            .id(("buffer", ix))
            .mx_1()
            .py(px(3.))
            .pl(px(8. + 14. * indent as f32))
            .pr_2()
            .rounded_sm()
            .text_color(color)
            .truncate()
            .when(selected, |d| d.bg(theme::selection()))
            .when(indent == 0, |d| d.font_weight(FontWeight::SEMIBOLD))
            .hover(|s| s.bg(theme::selection()))
            .cursor_pointer()
            .child(label)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.select(sel.clone(), cx);
                this.focus_input(window, cx);
            }))
            .into_any_element()
    }

    fn render_header(&self) -> impl IntoElement {
        let (title, topic, lag) = match self.current() {
            None => (SharedString::from("sanirc"), String::new(), None),
            Some((ni, bi)) => {
                let net = &self.networks[ni];
                let b = &net.buffers[bi];
                let title = if bi == 0 {
                    net.label()
                } else {
                    b.title.clone()
                };
                let topic = match b.kind {
                    BufferKind::Channel => net
                        .conn
                        .state()
                        .channel(&b.target)
                        .and_then(|c| c.topic.as_deref())
                        .map(|t| formatting::strip(&net.decode(t)))
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                (title, topic, net.lag)
            }
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .h(px(36.))
            .px_3()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::dim())
                    .child(topic),
            )
            .children(lag.map(|l| {
                div()
                    .flex_none()
                    .text_color(theme::dim())
                    .child(format!("lag {} ms", l.as_millis()))
            }))
    }

    fn render_line(
        &mut self,
        ix: usize,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(line) = self.current_buffer().lines.get(ix) else {
            return div().into_any_element();
        };
        let text_color = match line.kind {
            LineKind::Event => theme::dim(),
            LineKind::Error => theme::error(),
            _ => theme::text(),
        };
        let prefix_color = line.prefix_color.unwrap_or(match line.kind {
            LineKind::Error => theme::error(),
            LineKind::Event => theme::dim(),
            _ => theme::text(),
        });
        div()
            .flex()
            .flex_row()
            .w_full()
            .gap_2()
            .px_3()
            .py(px(1.))
            .when(line.highlight, |d| d.bg(theme::highlight_bg()))
            .child(
                div()
                    .flex_none()
                    .text_color(theme::dim())
                    .child(line.time.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .w(px(120.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(prefix_color)
                    .child(line.prefix.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(text_color)
                    .child(styled_text(&line.text, text_color, window)),
            )
            .into_any_element()
    }

    fn render_userlist(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (ni, bi) = self.current()?;
        let members = {
            let net = &self.networks[ni];
            let b = &net.buffers[bi];
            if b.kind != BufferKind::Channel || !b.joined {
                return None;
            }
            let st = net.conn.state();
            let prefix = st.isupport.prefix();
            let mut members: Vec<(usize, String, SharedString, Hsla)> = st
                .members(&b.target)
                .into_iter()
                .map(|(u, m)| {
                    let top = m.modes.first().copied();
                    let rank = top.and_then(|x| prefix.rank(x)).unwrap_or(usize::MAX);
                    let sym = top
                        .and_then(|x| prefix.symbol_for_mode(x))
                        .map(|s| (s as char).to_string())
                        .unwrap_or_default();
                    let nick = net.decode(&u.nick);
                    (
                        rank,
                        nick.to_lowercase(),
                        format!("{sym}{nick}").into(),
                        theme::nick_color(&u.nick),
                    )
                })
                .collect();
            members.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            members
        };
        self.userlist = members
            .into_iter()
            .map(|(_, _, name, color)| (name, color))
            .collect();
        let count = self.userlist.len();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(180.))
                .bg(theme::panel())
                .border_l_1()
                .border_color(theme::border())
                .child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(theme::dim())
                        .child(format!("{count} users")),
                )
                .child(
                    uniform_list(
                        "userlist",
                        count,
                        cx.processor(|this, range: Range<usize>, _window, _cx| {
                            range
                                .filter_map(|i| this.userlist.get(i))
                                .map(|(name, color)| {
                                    div()
                                        .px_3()
                                        .truncate()
                                        .text_color(*color)
                                        .child(name.clone())
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .flex_1(),
                )
                .into_any_element(),
        )
    }

    fn render_input_bar(&self) -> impl IntoElement {
        let nick = match self.current_net() {
            Some(ni) => self.networks[ni].decode(&self.networks[ni].conn.state().nick),
            None => self.default_nick.clone(),
        };
        div()
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .bg(theme::panel())
            .border_t_1()
            .border_color(theme::border())
            .child(div().flex_none().text_color(theme::accent()).child(nick))
            .child(div().flex_1().min_w_0().child(self.input.clone()))
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list_state = self.current_buffer().list.clone();
        let userlist = self.render_userlist(cx);
        div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::history_prev))
            .on_action(cx.listener(Self::history_next))
            .on_action(cx.listener(Self::complete))
            .on_action(cx.listener(|this, _: &NextBuffer, _, cx| this.cycle(1, cx)))
            .on_action(cx.listener(|this, _: &PrevBuffer, _, cx| this.cycle(-1, cx)))
            .on_action(cx.listener(Self::quit))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::background())
            .text_color(theme::text())
            .font_family(theme::font_family())
            .text_size(px(14.))
            .child(self.render_header())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_sidebar(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().flex_1().min_h_0().child(
                                    list(
                                        list_state,
                                        cx.processor(|this, ix: usize, window, cx| {
                                            this.render_line(ix, window, cx)
                                        }),
                                    )
                                    .size_full(),
                                ),
                            )
                            .child(self.render_input_bar()),
                    )
                    .children(userlist),
            )
    }
}

fn styled_text(text: &str, base: Hsla, window: &Window) -> StyledText {
    let (plain, spans) = formatting::parse(text);
    if plain.is_empty() {
        return StyledText::new(SharedString::default());
    }
    let font = window.text_style().font();
    let color_of = |c: Color| match c {
        Color::Palette(n) => theme::irc_color(n),
        Color::Rgb(v) => Some(theme::rgb_color(v)),
    };
    let runs = spans
        .iter()
        .map(|span| {
            let s = span.style;
            let mut f = font.clone();
            if s.bold {
                f.weight = FontWeight::BOLD;
            }
            if s.italic {
                f.style = FontStyle::Italic;
            }
            let mut fg = s.fg.and_then(color_of);
            let mut bg = s.bg.and_then(color_of);
            if s.reverse {
                std::mem::swap(&mut fg, &mut bg);
                fg = fg.or(Some(theme::background()));
                bg = bg.or(Some(base));
            }
            TextRun {
                len: span.range.len(),
                font: f,
                color: fg.unwrap_or(base),
                background_color: bg,
                underline: s.underline.then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                }),
                strikethrough: s.strikethrough.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                }),
            }
        })
        .collect();
    StyledText::new(plain).with_runs(runs)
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

fn default_nick() -> String {
    let raw = std::env::var("SANIRC_NICK")
        .or_else(|_| std::env::var("USERNAME"))
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default();
    let nick: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "[]\\`_^{|}-".contains(*c))
        .collect();
    match nick.chars().next() {
        Some(c) if !c.is_ascii_digit() && c != '-' => nick,
        _ => "sanirc".into(),
    }
}
