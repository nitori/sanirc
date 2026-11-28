//! The main window: buffer list, scrollback, user list and input line.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context, CursorStyle, DispatchPhase,
    Entity, FocusHandle, Focusable, FontStyle, FontWeight, Hsla, ListOffset, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, StrikethroughStyle,
    StyledText, Subscription, TextLayout, TextRun, UnderlineStyle, Window, anchored, canvas,
    deferred, div, list, point, prelude::*, px, uniform_list,
};
use sanirc_client::proto::formatting::{self, Color};
use sanirc_client::proto::{Command, Message};
use sanirc_client::{ClientCommand, Connection, Event, MessageEvent, MessageKind};
use sanirc_config::{Config, Paths, Server};
use sanirc_net::{TlsMode, TransportEvent};
use sanirc_text::{Inline, RichText, Style, Templates, TextEvent, passes};

use crate::actions::*;
use crate::buffer::{Activity, Buffer, BufferKind, Line, LineKind};
use crate::input::{self, InputEvent, TextInput};
use crate::menu::{MenuEvent, MenuItem, PopupMenu};
use crate::network::{Network, NetworkSpec, RAW_TARGET};
use crate::selection::{self, CopyLine, Granularity, TextPos, TextSelection};
use crate::theme;

const COMMANDS: &[&str] = &[
    "clear",
    "close",
    "connect",
    "ctcp",
    "disconnect",
    "help",
    "join",
    "me",
    "msg",
    "networks",
    "nick",
    "notice",
    "part",
    "query",
    "quit",
    "quote",
    "raw",
    "rawlog",
    "reconnect",
    "reload",
    "server",
    "testbuffer",
    "topic",
    "whois",
];
const HISTORY_MAX: usize = 500;
/// Pastes with at least this many lines ask before sending.
const PASTE_CONFIRM_LINES: usize = 3;
/// Height of the buffer title row and the user count above the user list.
const HEADER_HEIGHT: f32 = 30.;

#[derive(Clone, Copy, Debug)]
enum Scroll {
    Lines(i32),
    Pages(i32),
    Top,
    Bottom,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Status,
    /// The local test buffer (`/testbuffer`).
    Test,
    Buffer {
        net: u64,
        target: Vec<u8>,
    },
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
    paths: Option<Paths>,
    config: Config,
    status: Buffer,
    /// How text events are formatted into lines.
    templates: Templates,
    /// Local sample buffer for testing rendering and menus.
    test: Option<Buffer>,
    networks: Vec<Network>,
    selected: Selection,
    next_id: u64,
    default_nick: String,
    history: Vec<String>,
    history_pos: Option<usize>,
    history_draft: String,
    completion: Option<Completion>,
    /// User list of the current channel, rebuilt on render.
    userlist: Vec<UserRow>,
    /// Scrollback lines painted in the last frame, for mouse hit testing.
    hits: Rc<RefCell<Vec<Hit>>>,
    /// A mouse selection drag is in progress in the scrollback.
    dragging: bool,
    show_userlist: bool,
    /// The open popup menu, if any.
    menu: Option<OpenMenu>,
    show_menubar: bool,
    /// A multi-line paste waiting for the user's choice.
    paste: Option<Vec<String>>,
    /// Scrollback line whose link is under the mouse (pointer cursor).
    hover_link: Option<u64>,
    /// Link under the mouse button; opened if the click doesn't become a drag.
    pressed_link: Option<LinkTarget>,
    window_active: bool,
    _subscriptions: Vec<Subscription>,
    /// Where the menu bar titles were painted.
    bar_titles: Rc<RefCell<[Bounds<Pixels>; MENU_BAR.len()]>>,
}

struct OpenMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    /// Index into `MENU_BAR` when this is a menu bar menu.
    bar: Option<usize>,
    _events: Subscription,
}

/// What a clicked link opens.
#[derive(Clone, Debug, PartialEq)]
enum LinkTarget {
    Url(String),
    Channel(String),
}

struct UserRow {
    /// Nick with its status symbol, as shown.
    display: SharedString,
    nick: String,
    /// `nick!user@host`, when known.
    mask: Option<String>,
    color: Hsla,
}

/// Where a scrollback line was painted.
struct Hit {
    line: u64,
    row: Bounds<Pixels>,
    text: TextLayout,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Workspace {
    pub fn new(paths: Option<Paths>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Type a message or /command", cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &input,
                window,
                |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::PasteLines(lines) => this.on_paste_lines(lines.clone(), cx),
                    InputEvent::ContextMenu(position) => {
                        this.input_context_menu(*position, window, cx)
                    }
                },
            ),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                // Leaving a buffer read to the bottom: what arrives next is new.
                if !this.window_active && this.current_buffer().at_bottom() {
                    this.current_buffer_mut().marker = None;
                }
                cx.notify();
            }),
        ];
        let nick = default_nick();
        let mut status = Buffer::new(BufferKind::Status, Vec::new(), "sanirc");
        status.push(
            Line::event("Welcome to sanirc."),
            Activity::None,
            true,
            true,
        );
        let mut ws = Self {
            focus_handle: cx.focus_handle(),
            input,
            paths,
            config: Config::default(),
            status,
            templates: Templates::default(),
            test: None,
            networks: Vec::new(),
            selected: Selection::Status,
            next_id: 1,
            default_nick: nick,
            history: Vec::new(),
            history_pos: None,
            history_draft: String::new(),
            completion: None,
            userlist: Vec::new(),
            hits: Rc::default(),
            dragging: false,
            show_userlist: true,
            menu: None,
            show_menubar: true,
            paste: None,
            hover_link: None,
            pressed_link: None,
            window_active: true,
            _subscriptions: subscriptions,
            bar_titles: Rc::default(),
        };
        match &ws.paths {
            Some(paths) => match sanirc_config::create_networks_file(paths, &ws.default_nick) {
                Ok(true) => ws.status_line(Line::event(format!(
                    "Created {} with a starter network list.",
                    paths.networks().display()
                ))),
                Ok(false) => {}
                Err(e) => ws.status_line(Line::error(format!(
                    "Cannot create {}: {e}",
                    paths.networks().display()
                ))),
            },
            None => ws.status_line(Line::error(
                "No configuration directory found; set SANIRC_CONFIG_DIR. Using defaults.",
            )),
        }
        ws.load_config();
        ws.networks_hint();
        ws
    }

    fn status_line(&mut self, line: Line) {
        let line = self.enrich(None, 0, line);
        let shown = self.selected == Selection::Status;
        let seen = shown && self.window_active && self.status.at_bottom();
        self.status.push(line, Activity::None, shown, seen);
    }

    /// (Re)read the configuration files. Open networks pick up changes on their
    /// next connection.
    fn load_config(&mut self) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let (config, warnings, errors) = Config::load(&paths);
        for e in errors {
            for line in e.to_string().lines() {
                self.status_line(Line::error(line));
            }
            self.status_line(Line::error(
                "The file was left untouched; using defaults until it is fixed (then /reload).",
            ));
        }
        for w in warnings {
            self.status_line(Line::new(LineKind::Event, "warn", w).colored(theme::warning()));
        }
        if let Some(nick) = &config.networks.identity.nick {
            self.default_nick = nick.clone();
        }
        self.config = config;
        for ni in 0..self.networks.len() {
            let Some(name) = self.networks[ni].spec.name.clone() else {
                continue;
            };
            match self.spec_for(&name) {
                Some(Ok(spec)) => self.networks[ni].spec = spec,
                Some(Err(e)) => self.push(ni, 0, Line::error(e), Activity::Highlight),
                None => {}
            }
        }
    }

    fn networks_hint(&mut self) {
        let names: Vec<&str> = self
            .config
            .networks
            .networks
            .iter()
            .map(|n| n.name.as_str())
            .collect();
        let line = if names.is_empty() {
            "No networks configured.".to_string()
        } else {
            format!(
                "Networks: {}. Connect with /connect <name>.",
                names.join(", ")
            )
        };
        self.status_line(Line::event(line));
        self.status_line(Line::event(format!(
            "Or connect anywhere with /server <host> [port] [-plain] [-insecure] as {}.",
            self.default_nick
        )));
        if let Some(paths) = &self.paths {
            let text = format!(
                "Networks live in {}; edit it and /reload.",
                paths.networks().display()
            );
            self.status_line(Line::event(text));
        }
    }

    /// Connect every network marked `autoconnect`.
    pub fn autoconnect(&mut self, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .config
            .networks
            .networks
            .iter()
            .filter(|n| n.autoconnect)
            .map(|n| n.name.clone())
            .collect();
        for name in names {
            self.connect_named(&name, cx);
        }
    }

    /// Connection settings for a configured network; `None` if there is none by that name.
    fn spec_for(&self, name: &str) -> Option<Result<NetworkSpec, String>> {
        let entry = self.config.networks.find(name)?;
        let client = entry.connection_config(
            &self.config.networks.identity,
            &self.config.secrets,
            &self.default_nick,
        );
        Some(client.map(|client| NetworkSpec {
            name: Some(entry.name.clone()),
            servers: entry.servers.clone(),
            accept_invalid_cert: entry.accept_invalid_cert,
            client,
            reconnect: entry.reconnect,
        }))
    }

    fn adhoc_spec(&self, host: String, port: Option<u16>, tls: TlsMode) -> NetworkSpec {
        let mut client = self.config.networks.adhoc_config(&self.default_nick);
        client.nick = self.default_nick.clone();
        NetworkSpec {
            name: None,
            servers: vec![Server {
                host,
                port,
                tls: tls != TlsMode::Off,
            }],
            accept_invalid_cert: tls == TlsMode::Insecure,
            client,
            reconnect: true,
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
            Selection::Status | Selection::Test => None,
            Selection::Buffer { net, .. } => self.net_index(*net),
        }
    }

    /// `(network index, buffer index)` of the selected buffer.
    fn current(&self) -> Option<(usize, usize)> {
        match &self.selected {
            Selection::Status | Selection::Test => None,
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
            None => match (&self.selected, &self.test) {
                (Selection::Test, Some(test)) => test,
                _ => &self.status,
            },
        }
    }

    fn current_buffer_mut(&mut self) -> &mut Buffer {
        match self.current() {
            Some((ni, bi)) => &mut self.networks[ni].buffers[bi],
            None => match (&self.selected, &mut self.test) {
                (Selection::Test, Some(test)) => test,
                _ => &mut self.status,
            },
        }
    }

    /// Channel or query target of the selected buffer.
    fn current_target(&self) -> Option<(usize, Vec<u8>)> {
        let (ni, bi) = self.current()?;
        let b = &self.networks[ni].buffers[bi];
        matches!(b.kind, BufferKind::Channel | BufferKind::Query).then(|| (ni, b.target.clone()))
    }

    fn set_selection(&mut self, sel: Selection) {
        // Leaving a buffer read to the bottom: what arrives next is new.
        if sel != self.selected && self.current_buffer().at_bottom() {
            self.current_buffer_mut().marker = None;
        }
        self.paste = None;
        self.selected = sel;
        self.completion = None;
        self.dragging = false;
        self.hits.borrow_mut().clear();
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
        if self.test.is_some() {
            v.push(Selection::Test);
        }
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

    // ------------------------------------------------------- text selection

    /// Scrollback position under `pos` (window coordinates), clamped to the
    /// nearest painted line, plus that line's displayed text.
    fn hit_test(&self, pos: Point<Pixels>) -> Option<(TextPos, String)> {
        self.hit_info(pos).map(|(p, plain, _)| (p, plain))
    }

    /// Like `hit_test`, plus whether `pos` is left of the text (time and nick
    /// columns) on the line's own row.
    fn hit_info(&self, pos: Point<Pixels>) -> Option<(TextPos, String, bool)> {
        let hits = self.hits.borrow();
        let dist = |b: &Bounds<Pixels>| {
            if pos.y < b.top() {
                f32::from(b.top() - pos.y)
            } else if pos.y > b.bottom() {
                f32::from(pos.y - b.bottom())
            } else {
                0.
            }
        };
        let hit = hits
            .iter()
            .min_by(|a, b| dist(&a.row).total_cmp(&dist(&b.row)))?;
        let plain = self
            .current_buffer()
            .line(hit.line)?
            .body
            .text()
            .to_string();
        let on_row = pos.y >= hit.row.top() && pos.y <= hit.row.bottom();
        let offset = if pos.y < hit.row.top() {
            0
        } else if pos.y > hit.row.bottom() {
            plain.len()
        } else {
            text_offset(&hit.text, &plain, pos)
        };
        let in_columns = on_row && pos.x < hit.text.bounds().left();
        Some((TextPos::new(hit.line, offset), plain, in_columns))
    }

    /// The entity (link, channel, nick) in a line's body under `pos`, if the
    /// pointer is on the text itself.
    fn entity_under(&self, pos: Point<Pixels>) -> Option<(u64, Inline)> {
        let (p, _, in_columns) = self.hit_info(pos)?;
        if in_columns {
            return None;
        }
        // The offset is clamped to the nearest line; make sure we're on it.
        let hits = self.hits.borrow();
        let hit = hits.iter().find(|h| h.line == p.line)?;
        if !hit.text.bounds().contains(&pos) {
            return None;
        }
        let line = self.current_buffer().line(p.line)?;
        let (_, inline) = line.body.entity_at(p.offset)?;
        Some((p.line, inline.clone()))
    }

    /// The link under `pos` in the scrollback.
    fn link_at(&self, pos: Point<Pixels>) -> Option<(u64, LinkTarget)> {
        let (line, inline) = self.entity_under(pos)?;
        let target = match inline {
            Inline::Link { target, .. } => LinkTarget::Url(target),
            Inline::Channel { name, .. } => LinkTarget::Channel(name),
            _ => return None,
        };
        Some((line, target))
    }

    /// Run the enrichment passes on a new line: links everywhere but the raw
    /// log, and channel members' names as nicks.
    fn enrich(&self, ni: Option<usize>, bi: usize, mut line: Line) -> Line {
        if line.kind == LineKind::Raw {
            return line;
        }
        let Some(ni) = ni else {
            line.body = passes::links(line.body, b"#&");
            return line;
        };
        let net = &self.networks[ni];
        let st = net.conn.state();
        let body = passes::links(std::mem::take(&mut line.body), st.isupport.chantypes());
        let buf = &net.buffers[bi];
        line.body = match buf.kind {
            BufferKind::Channel => match st.channel(&buf.target) {
                Some(chan) => {
                    passes::nicks(body, |w| chan.members.contains_key(&st.key(w.as_bytes())))
                }
                None => body,
            },
            BufferKind::Query => passes::nicks(body, |w| {
                net.same_name(w.as_bytes(), &buf.target) || st.is_me(w.as_bytes())
            }),
            _ => body,
        };
        line
    }

    fn scrollback_hover(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging {
            return;
        }
        let hover = self.link_at(ev.position).map(|(line, _)| line);
        if hover != self.hover_link {
            self.hover_link = hover;
            cx.notify();
        }
    }

    fn open_link(&mut self, link: &LinkTarget, cx: &mut Context<Self>) {
        match link {
            LinkTarget::Url(url) => cx.open_url(url),
            LinkTarget::Channel(name) => self.open_channel(name, cx),
        }
    }

    /// Switch to `name` if we're in it, else join it.
    fn open_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(ni) = self.require_net() else { return };
        let net = &self.networks[ni];
        match net.find(name.as_bytes()) {
            Some(bi) if net.buffers[bi].joined => {
                let sel = self.selection_for(ni, bi);
                self.select(sel, cx);
            }
            _ => self.execute(&format!("/join {name}"), cx),
        }
    }

    fn scrollback_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((pos, plain)) = self.hit_test(ev.position) else {
            return;
        };
        self.pressed_link = (ev.click_count == 1 && !ev.modifiers.shift)
            .then(|| self.link_at(ev.position).map(|(_, l)| l))
            .flatten();
        let granularity = match ev.click_count {
            0 | 1 => Granularity::Char,
            2 => Granularity::Word,
            _ => Granularity::Line,
        };
        let (from, to) = selection_unit(granularity, pos, &plain);
        let buf = self.current_buffer_mut();
        match &mut buf.selection {
            Some(sel) if ev.modifiers.shift => sel.extend_from_far_end(from, to),
            sel => *sel = Some(TextSelection::new(granularity, from, to)),
        }
        self.dragging = true;
        // Only one selection at a time, so Ctrl+C copies this one.
        self.input.update(cx, |i, cx| i.collapse_selection(cx));
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        // Scroll when dragging past the top or bottom edge.
        let list = self.current_buffer().list.clone();
        let view = list.viewport_bounds();
        let limit = px(60.);
        if position.y < view.top() {
            list.scroll_by((position.y - view.top()).max(-limit));
        } else if position.y > view.bottom() {
            list.scroll_by((position.y - view.bottom()).min(limit));
        }
        let Some((pos, plain)) = self.hit_test(position) else {
            return;
        };
        if let Some(sel) = &mut self.current_buffer_mut().selection {
            let (from, to) = selection_unit(sel.granularity, pos, &plain);
            sel.extend(from, to);
            cx.notify();
        }
    }

    fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.dragging) {
            return;
        }
        let buf = self.current_buffer_mut();
        let clicked = buf.selection.as_ref().is_none_or(TextSelection::is_empty);
        if clicked {
            buf.selection = None;
        }
        // A click (no drag) on a link opens it.
        if let Some(link) = self.pressed_link.take()
            && clicked
        {
            self.open_link(&link, cx);
        }
        self.focus_input(window, cx);
        cx.notify();
    }

    /// Right-click in the scrollback: a menu for what is under the pointer
    /// (selection, link, nick) followed by actions on the line.
    fn scrollback_context_menu(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut sections: Vec<Vec<MenuItem>> = Vec::new();
        let buf = self.current_buffer();
        if buf.selection.as_ref().is_some_and(|s| !s.is_empty()) {
            sections.push(vec![
                MenuItem::action("Copy", CopySelection),
                MenuItem::action("Clear selection", ClearSelection),
            ]);
        }
        if let Some((_, link)) = self.link_at(ev.position) {
            sections.push(match link {
                LinkTarget::Url(url) => vec![
                    MenuItem::header(truncate_label(&url, 50)),
                    MenuItem::action("Open link", OpenUrl { url: url.clone() }),
                    MenuItem::action("Copy link", CopyText { text: url }),
                ],
                LinkTarget::Channel(name) => {
                    let joined = self.current_net().is_some_and(|ni| {
                        let net = &self.networks[ni];
                        net.find(name.as_bytes())
                            .is_some_and(|bi| net.buffers[bi].joined)
                    });
                    vec![
                        MenuItem::header(name.clone()),
                        MenuItem::action(
                            if joined {
                                "Switch to channel"
                            } else {
                                "Join channel"
                            },
                            OpenChannel { name: name.clone() },
                        )
                        .disabled(
                            !self
                                .current_net()
                                .is_some_and(|ni| self.networks[ni].is_online()),
                        ),
                        MenuItem::action("Copy channel name", CopyText { text: name }),
                    ]
                }
            });
        }
        let info = self.hit_info(ev.position);
        if let Some(nick) = self.nick_at(ev.position) {
            let mask = self.mask_of(&nick);
            let mut items = vec![MenuItem::header(nick.clone())];
            items.extend(self.nick_menu(&nick, mask.as_deref(), cx));
            sections.push(items);
        }
        if let Some((p, _, _)) = &info
            && let Some(line) = self.current_buffer().line(p.line)
        {
            let text = selection::copy_text(
                &[CopyLine {
                    time: &line.time_text(),
                    prefix: line.prefix.text(),
                    is_message: line.kind == LineKind::Message,
                    text: line.body.text(),
                    span: selection::LineSpan {
                        text: 0..line.body.len(),
                        whole: true,
                    },
                }],
                "\n",
            );
            sections.push(vec![MenuItem::action("Copy line", CopyText { text })]);
        }
        sections.push(vec![MenuItem::action("Clear buffer", ClearBuffer)]);

        let mut items = Vec::new();
        for (i, section) in sections.into_iter().enumerate() {
            if i > 0 {
                items.push(MenuItem::separator());
            }
            items.extend(section);
        }
        self.open_menu(items, ev.position, window, cx);
    }

    /// The nick a scrollback position refers to: the nick in the left column,
    /// or a nick entity in the text (sender of an action, a channel member's
    /// name, …).
    fn nick_at(&self, pos: Point<Pixels>) -> Option<String> {
        let (p, _, in_columns) = self.hit_info(pos)?;
        if in_columns {
            let line = self.current_buffer().line(p.line)?;
            return line.prefix.first_nick().map(str::to_string);
        }
        match self.entity_under(pos)? {
            (_, Inline::Nick { nick, .. }) => Some(nick),
            _ => None,
        }
    }

    /// `nick!user@host` if the client knows it.
    fn mask_of(&self, nick: &str) -> Option<String> {
        let net = &self.networks[self.current_net()?];
        let u = net.conn.state().user(nick.as_bytes())?;
        Some(format!(
            "{nick}!{}@{}",
            net.decode(u.user.as_ref()?),
            net.decode(u.host.as_ref()?)
        ))
    }

    /// Right-click on the input line.
    fn input_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.input.read(cx);
        let has_selection = input.has_selection();
        let empty = input.text().is_empty();
        let items = vec![
            MenuItem::action("Cut", input::Cut).disabled(!has_selection),
            MenuItem::action("Copy", input::Copy).disabled(!has_selection),
            MenuItem::action("Paste", input::Paste),
            MenuItem::separator(),
            MenuItem::action("Select all", input::SelectAll).disabled(empty),
        ];
        self.open_menu(items, position, window, cx);
    }

    /// Right-click on the title row.
    fn header_context_menu(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = Vec::new();
        if let Some((ni, bi)) = self.current() {
            let net = &self.networks[ni];
            let b = &net.buffers[bi];
            if b.kind == BufferKind::Channel {
                let topic = net
                    .conn
                    .state()
                    .channel(&b.target)
                    .and_then(|c| c.topic.as_deref())
                    .map(|t| net.decode(t))
                    .unwrap_or_default();
                items.push(
                    MenuItem::action(
                        "Copy topic",
                        CopyText {
                            text: formatting::strip(&topic),
                        },
                    )
                    .disabled(topic.is_empty()),
                );
                items.push(
                    MenuItem::action(
                        "Edit topic…",
                        SetInput {
                            text: format!("/topic {topic}"),
                        },
                    )
                    .disabled(!b.joined),
                );
                items.push(MenuItem::separator());
            }
        }
        items.push(MenuItem::action("Clear buffer", ClearBuffer));
        items.push(MenuItem::action("Close", CloseBuffer).disabled(self.current().is_none()));
        self.open_menu(items, ev.position, window, cx);
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.paste.take().is_some() || self.current_buffer_mut().selection.take().is_some() {
            cx.notify();
        }
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let buf = self.current_buffer();
        let Some(sel) = &buf.selection else {
            return;
        };
        let Some((first, last)) = sel.lines() else {
            return;
        };
        let found: Vec<(u64, &Line, String)> = (first..=last)
            .filter_map(|id| buf.line(id).map(|l| (id, l, l.time_text())))
            .collect();
        let lines: Vec<CopyLine<'_>> = found
            .iter()
            .filter_map(|(id, l, time)| {
                Some(CopyLine {
                    time,
                    prefix: l.prefix.text(),
                    is_message: l.kind == LineKind::Message,
                    text: l.body.text(),
                    span: sel.span(*id, l.body.len())?,
                })
            })
            .collect();
        let newline = if cfg!(windows) { "\r\n" } else { "\n" };
        let text = selection::copy_text(&lines, newline);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Invisible element ahead of the scrollback list: forgets last frame's line
    /// positions before the list records new ones, and follows the mouse
    /// window-wide while a selection drag is in progress.
    fn scrollback_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hits = self.hits.clone();
        let dragging = self.dragging;
        let ws = cx.entity().downgrade();
        canvas(
            move |_, _, _| hits.borrow_mut().clear(),
            move |_, _, window, _| {
                if !dragging {
                    return;
                }
                let w = ws.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    w.update(cx, |this, cx| {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            this.drag_to(ev.position, cx);
                        } else {
                            // The button was released outside the window.
                            this.end_drag(window, cx);
                        }
                    })
                    .ok();
                });
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                        ws.update(cx, |this, cx| this.end_drag(window, cx)).ok();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    // --------------------------------------------------------------- output

    /// Lines added to this buffer now are seen: it is selected, scrolled to
    /// the bottom, and the window has focus. `None` is the status buffer.
    fn is_seen(&self, buffer: Option<(usize, usize)>) -> bool {
        self.window_active
            && self.current() == buffer
            && match buffer {
                Some((ni, bi)) => self.networks[ni].buffers[bi].at_bottom(),
                None => self.current_buffer().at_bottom(),
            }
    }

    /// A line for a text event, formatted with the current templates.
    fn event_line(&self, event: TextEvent) -> Line {
        Line::from_event(&self.templates, event)
    }

    fn push(&mut self, ni: usize, bi: usize, line: Line, level: Activity) {
        let line = self.enrich(Some(ni), bi, line);
        let visible = self.current() == Some((ni, bi));
        let seen = self.is_seen(Some((ni, bi)));
        self.networks[ni].buffers[bi].push(line, level, visible, seen);
    }

    fn push_current(&mut self, line: Line) {
        match self.current() {
            Some((ni, bi)) => self.push(ni, bi, line, Activity::Events),
            None => {
                let line = self.enrich(None, 0, line);
                let seen = self.is_seen(None);
                self.current_buffer_mut()
                    .push(line, Activity::None, true, seen)
            }
        }
    }

    fn reset_marker(&mut self) {
        self.current_buffer_mut().marker = None;
    }

    /// Scroll so the marker line is near the top of the view.
    fn jump_to_marker(&mut self) {
        let buf = self.current_buffer();
        let Some(ix) = buf
            .marker
            .and_then(|id| id.checked_sub(buf.first_id))
            .and_then(|ix| usize::try_from(ix).ok())
            .filter(|&ix| ix < buf.lines.len())
        else {
            return self.push_current(Line::event("No marker line in this buffer."));
        };
        buf.list.scroll_to(ListOffset {
            item_ix: ix.saturating_sub(2),
            offset_in_item: px(0.),
        });
    }

    // ---------------------------------------------------------------- paste

    fn on_paste_lines(&mut self, lines: Vec<String>, cx: &mut Context<Self>) {
        let lines: Vec<String> = lines.into_iter().filter(|l| !l.trim().is_empty()).collect();
        if lines.len() < PASTE_CONFIRM_LINES {
            let joined = lines.join(" ");
            self.input.update(cx, |i, cx| i.insert(&joined, cx));
            return;
        }
        if self.current_target().is_none() {
            self.push_current(Line::error(format!(
                "Pasting {} lines needs a channel or query.",
                lines.len()
            )));
        } else {
            self.paste = Some(lines);
        }
        cx.notify();
    }

    /// Send the pending paste line by line (throttled by the connection).
    /// Lines starting with `/` are sent as text, not run as commands.
    fn send_paste(&mut self, cx: &mut Context<Self>) {
        for line in self.paste.take().unwrap_or_default() {
            self.say(line, cx);
        }
        cx.notify();
    }

    fn join_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let joined = self.paste.take().unwrap_or_default().join(" ");
        self.input.update(cx, |i, cx| i.insert(&joined, cx));
        self.focus_input(window, cx);
        cx.notify();
    }

    fn render_paste_prompt(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let lines = self.paste.as_ref()?;
        let target = self
            .current_target()
            .map(|(ni, t)| self.networks[ni].decode(&t))
            .unwrap_or_default();
        let button = |id: &'static str, label: String, primary: bool| {
            div()
                .id(id)
                .flex_none()
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .border_1()
                .border_color(theme::border())
                .when(primary, |d| d.bg(theme::accent()))
                .hover(|s| s.bg(theme::selection()))
                .cursor_pointer()
                .child(label)
        };
        Some(
            div()
                .flex()
                .flex_none()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(theme::panel())
                .border_t_1()
                .border_color(theme::border())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::warning())
                        .child(format!("Paste {} lines to {target}?", lines.len())),
                )
                .child(
                    button(
                        "paste-send",
                        format!("Send {} messages (Enter)", lines.len()),
                        true,
                    )
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.send_paste(cx);
                            this.focus_input(window, cx);
                        },
                    )),
                )
                .child(
                    button("paste-join", "Join into one line".into(), false).on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.join_paste(window, cx)),
                    ),
                )
                .child(
                    button("paste-cancel", "Cancel (Esc)".into(), false).on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.paste = None;
                            this.focus_input(window, cx);
                            cx.notify();
                        },
                    )),
                ),
        )
    }

    /// The selected buffer if it belongs to network `ni`, else its server buffer.
    fn current_or_server(&self, ni: usize) -> usize {
        match self.current() {
            Some((cn, bi)) if cn == ni => bi,
            _ => 0,
        }
    }

    // ----------------------------------------------------------- connection

    /// Connect a configured network by name. Returns `false` if there is none.
    fn connect_named(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        match self.spec_for(name) {
            None => false,
            Some(Ok(spec)) => {
                self.open_network(spec, cx);
                true
            }
            Some(Err(e)) => {
                self.push_current(Line::error(e));
                true
            }
        }
    }

    /// Open a network and connect it. A configured network that is already open
    /// is reused (and reconnected if it is offline).
    fn open_network(&mut self, spec: NetworkSpec, cx: &mut Context<Self>) {
        let existing = spec.name.as_ref().and_then(|name| {
            self.networks.iter().position(|n| {
                n.spec
                    .name
                    .as_ref()
                    .is_some_and(|m| m.eq_ignore_ascii_case(name))
            })
        });
        if let Some(ni) = existing {
            let sel = self.selection_for(ni, 0);
            self.set_selection(sel);
            let net = &mut self.networks[ni];
            net.spec = spec;
            if net.is_online() || net.connecting {
                self.push_current(Line::event(
                    "Already connected. Use /reconnect to start over.",
                ));
            } else {
                net.attempts = 0;
                self.start_connection(ni, cx);
            }
            cx.notify();
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.networks.push(Network::new(id, spec));
        let ni = self.networks.len() - 1;
        let sel = self.selection_for(ni, 0);
        self.set_selection(sel);
        self.start_connection(ni, cx);
    }

    /// Start a fresh connection attempt to the network's current server.
    fn start_connection(&mut self, ni: usize, cx: &mut Context<Self>) {
        let generation = self.next_id;
        self.next_id += 1;
        let net = &mut self.networks[ni];
        net.reconnect = None;
        let Some(server) = net.server().cloned() else {
            self.push(
                ni,
                0,
                Line::error("No servers configured."),
                Activity::Highlight,
            );
            return;
        };
        let net_cfg = net.spec.net_config(&server);
        net.host = server.host.clone();
        net.generation = generation;
        net.connecting = true;
        net.registered = false;
        net.out = None;
        net.timer = None;
        net.timer_deadline = None;
        net.lag = None;
        net.conn = Connection::new(net.client_config(), Instant::now());
        let id = net.id;
        let note = match net_cfg.tls {
            TlsMode::Off => "plain text, not encrypted",
            TlsMode::Verified => "TLS",
            TlsMode::Insecure => "TLS, certificate NOT verified",
        };
        let text = format!("Connecting to {}:{} ({note})…", net_cfg.host, net_cfg.port);
        self.push(ni, 0, Line::event(text), Activity::None);

        let (out_tx, out_rx) = async_channel::unbounded::<Vec<u8>>();
        let (in_tx, in_rx) = async_channel::unbounded::<TransportEvent>();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move { sanirc_net::connect(&net_cfg).await })
                .await;
            match result {
                Ok(transport) => {
                    bg.spawn(sanirc_net::pump(transport, in_tx, out_rx))
                        .detach();
                    let update =
                        this.update(cx, |ws, cx| ws.on_connected(id, generation, out_tx, cx));
                    if update.is_err() {
                        return;
                    }
                    while let Ok(ev) = in_rx.recv().await {
                        let update =
                            this.update(cx, |ws, cx| ws.on_transport(id, generation, ev, cx));
                        if update.is_err() {
                            break;
                        }
                    }
                }
                Err(e) => {
                    let _ = this.update(cx, |ws, cx| {
                        ws.on_connect_failed(id, generation, e.to_string(), cx)
                    });
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// The network `id` if `generation` is still its current connection attempt.
    fn live(&self, id: u64, generation: u64) -> Option<usize> {
        self.net_index(id)
            .filter(|&ni| self.networks[ni].generation == generation)
    }

    fn on_connected(
        &mut self,
        id: u64,
        generation: u64,
        out: async_channel::Sender<Vec<u8>>,
        cx: &mut Context<Self>,
    ) {
        // A stale attempt drops `out` here, which closes its transport.
        let Some(ni) = self.live(id, generation) else {
            return;
        };
        let net = &mut self.networks[ni];
        net.connecting = false;
        net.out = Some(out);
        net.conn.handle_connected(Instant::now());
        self.push(ni, 0, Line::event("Connected."), Activity::Events);
        self.drive(ni, cx);
    }

    fn on_transport(
        &mut self,
        id: u64,
        generation: u64,
        ev: TransportEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(ni) = self.live(id, generation) else {
            return;
        };
        let conn = &mut self.networks[ni].conn;
        match ev {
            TransportEvent::Data(bytes) => conn.handle_bytes(&bytes, Instant::now()),
            TransportEvent::Closed(err) => {
                conn.handle_closed(err.unwrap_or_else(|| "connection closed by server".into()))
            }
        }
        self.drive(ni, cx);
    }

    fn on_connect_failed(&mut self, id: u64, generation: u64, err: String, cx: &mut Context<Self>) {
        let Some(ni) = self.live(id, generation) else {
            return;
        };
        self.networks[ni].connecting = false;
        let line = Line::error(format!("Connection failed: {err}"));
        self.push(ni, 0, line, Activity::Highlight);
        self.networks[ni].next_server();
        self.schedule_reconnect(ni, cx);
        cx.notify();
    }

    /// Try again later, with exponential backoff, if the network wants that.
    fn schedule_reconnect(&mut self, ni: usize, cx: &mut Context<Self>) {
        let net = &mut self.networks[ni];
        if !net.spec.reconnect {
            return;
        }
        let delay = net.reconnect_delay();
        net.attempts += 1;
        let (id, generation) = (net.id, net.generation);
        net.reconnect = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |ws, cx| {
                if let Some(ni) = ws.live(id, generation) {
                    // This task is running; let it finish instead of dropping it.
                    if let Some(task) = ws.networks[ni].reconnect.take() {
                        task.detach();
                    }
                    ws.start_connection(ni, cx);
                }
            });
        }));
        let text = format!(
            "Reconnecting in {} s (attempt {}). /disconnect cancels.",
            delay.as_secs(),
            self.networks[ni].attempts
        );
        self.push(ni, 0, Line::event(text), Activity::Events);
    }

    /// Send QUIT right away (bypassing the event loop) and hand it to the transport.
    fn quit_now(&mut self, ni: usize, reason: Option<String>) {
        let net = &mut self.networks[ni];
        if !net.is_online() {
            return;
        }
        if net.registered {
            net.rejoin = net.conn.rejoin_list();
        }
        net.conn.command(ClientCommand::Quit(reason));
        let now = Instant::now();
        while let Some(bytes) = net.conn.poll_transmit(now) {
            if let Some(out) = &net.out {
                let _ = out.try_send(bytes);
            }
        }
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
            self.apply_event(ni, ev, cx);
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

    fn apply_event(&mut self, ni: usize, ev: Event, cx: &mut Context<Self>) {
        let net = &self.networks[ni];
        let d = |b: &[u8]| net.decode(b);
        match ev {
            Event::RawIn(bytes) => self.raw_line(ni, false, &bytes, theme::dim()),
            Event::RawOut(bytes) => self.raw_line(ni, true, &bytes, theme::accent()),
            Event::Names { .. } | Event::SaslSucceeded => {}
            Event::Away { .. } | Event::Account { .. } | Event::HostChanged { .. } => {}
            Event::Registered { nick } => {
                let line = Line::event(format!("Registered as {}.", d(&nick)));
                let net = &mut self.networks[ni];
                net.registered = true;
                net.attempts = 0;
                self.push(ni, 0, line, Activity::Events);
            }
            Event::SaslFailed { reason } => {
                let required = net.spec.client.sasl.as_ref().is_some_and(|s| s.required);
                let next = if required {
                    "Disconnecting (sasl_required)."
                } else {
                    "Continuing without authentication."
                };
                let line = Line::error(format!("SASL authentication failed: {reason}. {next}"));
                self.push(ni, 0, line, Activity::Highlight);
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
                    (Some(u), Some(h)) => format!("{}@{}", d(u), d(h)),
                    _ => "unknown host".into(),
                };
                let (nick, chan) = (d(source.nick()), d(&channel));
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
                let line = self
                    .event_line(event)
                    .colored(theme::nick_color(source.nick()));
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
                self.push(ni, bi, line, Activity::Events);
            }
            Event::Parted {
                channel,
                source,
                reason,
                is_self,
            } => {
                let host = match (source.user(), source.host()) {
                    (Some(u), Some(h)) => format!("{}@{}", d(u), d(h)),
                    _ => "unknown host".into(),
                };
                let line = self.event_line(TextEvent::Part {
                    nick: d(source.nick()),
                    host,
                    channel: d(&channel),
                    reason: reason.map(|r| d(&r)).filter(|r| !r.is_empty()),
                });
                if let Some(bi) = net.find(&channel) {
                    if is_self {
                        self.networks[ni].buffers[bi].joined = false;
                    }
                    self.push(ni, bi, line, Activity::Events);
                }
            }
            Event::Kicked {
                channel,
                by,
                target,
                reason,
                is_self,
            } => {
                let kicker = by.map(|s| d(s.nick())).unwrap_or_else(|| "server".into());
                let (target, channel_name) = (d(&target), d(&channel));
                let reason = reason.map(|r| d(&r)).unwrap_or_default();
                let line = self.event_line(if is_self {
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
                if let Some(bi) = net.find(&channel) {
                    if is_self {
                        self.networks[ni].buffers[bi].joined = false;
                    }
                    let level = if is_self {
                        Activity::Highlight
                    } else {
                        Activity::Events
                    };
                    self.push(ni, bi, line, level);
                }
            }
            Event::Quit {
                source,
                reason,
                channels,
            } => {
                let host = match (source.user(), source.host()) {
                    (Some(u), Some(h)) => format!("{}@{}", d(u), d(h)),
                    _ => "unknown host".into(),
                };
                let line = self.event_line(TextEvent::Quit {
                    nick: d(source.nick()),
                    reason: reason.map(|r| d(&r)).unwrap_or_default(),
                    host,
                });
                let mut targets: Vec<usize> = channels.iter().filter_map(|c| net.find(c)).collect();
                targets.extend(net.find(source.nick()));
                for bi in targets {
                    self.push(ni, bi, line.clone(), Activity::Events);
                }
            }
            Event::NickChanged {
                old,
                new,
                is_self,
                channels,
            } => {
                let (old_nick, new_nick) = (d(&old), d(&new));
                let line = self.event_line(if is_self {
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
                    self.push(ni, bi, line.clone(), Activity::Events);
                }
            }
            Event::Topic {
                channel,
                topic,
                by,
                changed,
            } => {
                let line = self.event_line(match (changed, by) {
                    (true, Some(by)) => TextEvent::TopicChange {
                        nick: d(&by),
                        topic: d(&topic),
                        channel: d(&channel),
                    },
                    _ => TextEvent::Topic {
                        channel: d(&channel),
                        topic: d(&topic),
                    },
                });
                let bi = self.networks[ni].buffer_for(BufferKind::Channel, &channel);
                self.push(ni, bi, line, Activity::Events);
            }
            Event::TopicWhoTime {
                channel,
                setter,
                time,
            } => {
                let line = self.event_line(TextEvent::TopicSetBy {
                    channel: d(&channel),
                    setter: d(&setter),
                    time: time
                        .map(|t| {
                            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                                .strftime("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|| "an unknown date".into()),
                });
                if let Some(bi) = net.find(&channel) {
                    self.push(ni, bi, line, Activity::None);
                }
            }
            Event::Mode {
                target,
                source,
                changes,
            } => {
                let setter = source.filter(|s| !s.is_server()).map(|s| d(s.nick()));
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
                let line = self.event_line(TextEvent::Mode {
                    setter,
                    modes: modes.join(" "),
                    target: d(&target),
                });
                let bi = if net.conn.state().isupport.is_channel(&target) {
                    net.find(&target)
                } else {
                    Some(0)
                };
                if let Some(bi) = bi {
                    self.push(ni, bi, line, Activity::Events);
                }
            }
            Event::Lag(rtt) => self.networks[ni].lag = Some(rtt),
            Event::ServerText(msg) => self.on_server_text(ni, msg),
            Event::Error(e) => {
                let bi = self.current_or_server(ni);
                self.push(ni, bi, Line::error(e), Activity::Highlight);
            }
            Event::Disconnected {
                reason,
                requested,
                channels,
            } => {
                let line = self.event_line(TextEvent::Disconnected { reason });
                let net = &mut self.networks[ni];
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
                for bi in 0..self.networks[ni].buffers.len() {
                    self.push(ni, bi, line.clone(), Activity::Events);
                }
                if !requested {
                    // Failing before registration suggests trying another server.
                    if !was_registered {
                        self.networks[ni].next_server();
                    }
                    self.schedule_reconnect(ni, cx);
                }
            }
        }
    }

    /// Append a protocol line to the raw log, if it is open. Control characters
    /// are shown as symbols instead of being interpreted as formatting.
    fn raw_line(&mut self, ni: usize, outgoing: bool, bytes: &[u8], color: Hsla) {
        let Some(bi) = self.networks[ni].find(RAW_TARGET) else {
            return;
        };
        let text: String = self.networks[ni]
            .decode(bytes)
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
        let line = self.event_line(event).colored(color);
        self.push(ni, bi, line, Activity::None);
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
        let line = self.event_line(event);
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
            let line = self.event_line(TextEvent::ServerError { text });
            self.push(ni, bi, line, Activity::Messages);
        } else {
            let line = self.event_line(TextEvent::ServerText { text });
            self.push(ni, 0, line, Activity::Events);
        }
    }

    // ---------------------------------------------------------------- input

    fn submit(&mut self, _: &Submit, _window: &mut Window, cx: &mut Context<Self>) {
        if self.paste.is_some() {
            return self.send_paste(cx);
        }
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
                if !arg1.is_empty() && tail.is_empty() && self.connect_named(arg1, cx) {
                    return;
                }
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
                        "Usage: /connect <network> or /server <host> [port] [-plain] [-insecure]",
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
                let spec = self.adhoc_spec(host.to_string(), port, tls);
                self.open_network(spec, cx);
            }
            "disconnect" => self.disconnect(opt(args), cx),
            "reconnect" => self.reconnect(opt(args), cx),
            "networks" => self.list_networks(),
            "reload" => self.reload_config(),
            "rawlog" => self.show_raw_log(),
            "nick" => {
                if arg1.is_empty() {
                    return self.push_current(Line::error("Usage: /nick <nick>"));
                }
                match self.current_net() {
                    Some(ni) if self.networks[ni].is_online() => {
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
            "ctcp" => {
                let Some(ni) = self.require_net() else { return };
                let (cmd, cargs) = tail.split_once(' ').unwrap_or((tail, ""));
                if arg1.is_empty() || cmd.is_empty() {
                    return self
                        .push_current(Line::error("Usage: /ctcp <target> <command> [args]"));
                }
                let cmd = cmd.to_ascii_uppercase();
                let mut cargs = cargs.trim().to_string();
                if cmd == "PING" && cargs.is_empty() {
                    cargs = jiff::Timestamp::now().as_millisecond().to_string();
                }
                let body = if cargs.is_empty() {
                    cmd
                } else {
                    format!("{cmd} {cargs}")
                };
                let line = format!("PRIVMSG {arg1} :\x01{body}\x01");
                self.send(ni, ClientCommand::Raw(line.into_bytes()), cx);
            }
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
            "help" => self.show_help(),
            "testbuffer" => self.show_test_buffer(),
            _ => {
                let Some(ni) = self.require_net() else { return };
                self.send(ni, ClientCommand::Raw(rest.as_bytes().to_vec()), cx);
            }
        }
    }

    fn disconnect(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        let Some(ni) = self.require_net() else { return };
        let net = &mut self.networks[ni];
        let had_reconnect = net.reconnect.take().is_some();
        net.attempts = 0;
        if net.is_online() {
            self.send(ni, ClientCommand::Quit(reason), cx);
        } else if net.connecting {
            // Invalidate the attempt; its transport is dropped when it arrives.
            net.generation = 0;
            net.connecting = false;
            self.push_current(Line::event("Connection attempt cancelled."));
        } else if had_reconnect {
            self.push_current(Line::event("Reconnect cancelled."));
        } else {
            self.push_current(Line::error("Not connected."));
        }
    }

    fn reconnect(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        let Some(ni) = self.require_net() else { return };
        self.quit_now(ni, Some(reason.unwrap_or_else(|| "Reconnecting".into())));
        let net = &mut self.networks[ni];
        for b in &mut net.buffers {
            b.joined = false;
        }
        net.attempts = 0;
        self.start_connection(ni, cx);
    }

    fn reload_config(&mut self) {
        self.load_config();
        self.push_current(Line::event(
            "Configuration reloaded. Open networks use it from their next connection.",
        ));
        self.list_networks();
    }

    fn show_raw_log(&mut self) {
        let Some(ni) = self.require_net() else { return };
        let bi = self.networks[ni].buffer_for(BufferKind::Raw, RAW_TARGET);
        let sel = self.selection_for(ni, bi);
        self.set_selection(sel);
        if self.networks[ni].buffers[bi].lines.is_empty() {
            self.push(
                ni,
                bi,
                Line::event("Protocol lines from now on: << received, >> sent (secrets hidden)."),
                Activity::None,
            );
        }
    }

    /// Open the local test buffer, refilled with fresh sample lines.
    fn show_test_buffer(&mut self) {
        let own = match self.current_net() {
            Some(ni) => self.networks[ni].decode(&self.networks[ni].conn.state().nick),
            None => self.default_nick.clone(),
        };
        let (lines, marker) = crate::testbuffer::lines(&own, &self.templates);
        let mut buf = Buffer::new(BufferKind::Status, Vec::new(), "test buffer");
        for line in lines {
            let line = self.enrich(None, 0, line);
            buf.push(line, Activity::None, true, true);
        }
        buf.marker = Some(buf.line_id(marker));
        self.test = Some(buf);
        self.set_selection(Selection::Test);
    }

    fn show_help(&mut self) {
        self.push_current(Line::event(format!("Commands: /{}", COMMANDS.join(" /"))));
        self.push_current(Line::event(
            "/connect <network> uses networks.toml; /server <host> connects anywhere.",
        ));
        self.push_current(Line::event("Anything else is sent to the server as-is."));
    }

    fn open_config_folder(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = &self.paths else {
            return self.push_current(Line::error("No configuration directory."));
        };
        let dir = paths.config_dir.clone();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return self.push_current(Line::error(format!("Cannot create {}: {e}", dir.display())));
        }
        cx.open_with_system(&dir);
    }

    /// Put `text` into the input line, cursor at the end, and focus it.
    fn set_input(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |i, cx| i.set_text(text.to_string(), cx));
        self.completion = None;
        self.history_pos = None;
        self.focus_input(window, cx);
    }

    /// Jump to the buffer with the most important unread activity; among equals,
    /// the nearest one after the current buffer.
    fn jump_to_activity(&mut self, cx: &mut Context<Self>) {
        let entries = self.entries();
        let cur = entries
            .iter()
            .position(|s| *s == self.selected)
            .unwrap_or(0);
        let activity = |sel: &Selection| match sel {
            Selection::Status => self.status.activity,
            Selection::Test => self.test.as_ref().map(|b| b.activity).unwrap_or_default(),
            Selection::Buffer { net, target } => self
                .net_index(*net)
                .and_then(|ni| {
                    let n = &self.networks[ni];
                    n.find(target).map(|bi| n.buffers[bi].activity)
                })
                .unwrap_or_default(),
        };
        let n = entries.len();
        let mut best: Option<(Activity, &Selection)> = None;
        for d in 1..n {
            let sel = &entries[(cur + d) % n];
            let a = activity(sel);
            if a > Activity::None && best.is_none_or(|(b, _)| a > b) {
                best = Some((a, sel));
            }
        }
        if let Some((_, sel)) = best {
            let sel = sel.clone();
            self.select(sel, cx);
        }
    }

    fn scroll(&mut self, by: Scroll, cx: &mut Context<Self>) {
        let list = self.current_buffer().list.clone();
        let page = list.viewport_bounds().size.height;
        let line = px(18.);
        match by {
            Scroll::Lines(n) => list.scroll_by(line * n as f32),
            Scroll::Pages(n) => list.scroll_by((page - line * 2.).max(line) * n as f32),
            Scroll::Top => list.scroll_to(ListOffset::default()),
            Scroll::Bottom => list.scroll_to(ListOffset {
                item_ix: usize::MAX,
                offset_in_item: px(0.),
            }),
        }
        cx.notify();
    }

    fn list_networks(&mut self) {
        let entries = &self.config.networks.networks;
        if entries.is_empty() {
            return self.push_current(Line::event("No networks configured."));
        }
        let lines: Vec<String> = entries
            .iter()
            .map(|e| {
                let servers: Vec<String> = e
                    .servers
                    .iter()
                    .map(|s| {
                        let tls = if s.tls { "" } else { " (plain)" };
                        format!("{}:{}{tls}", s.host, s.port())
                    })
                    .collect();
                let open = self.networks.iter().find(|n| {
                    n.spec
                        .name
                        .as_ref()
                        .is_some_and(|m| m.eq_ignore_ascii_case(&e.name))
                });
                let state = match open {
                    Some(n) if n.is_online() => " [connected]",
                    Some(n) if n.connecting => " [connecting]",
                    Some(n) if n.reconnect.is_some() => " [waiting to reconnect]",
                    Some(_) => " [disconnected]",
                    None => "",
                };
                let auto = if e.autoconnect { " autoconnect" } else { "" };
                format!("{} — {}{auto}{state}", e.name, servers.join(", "))
            })
            .collect();
        for line in lines {
            self.push_current(Line::event(line));
        }
    }

    fn require_net(&mut self) -> Option<usize> {
        let ni = self.current_net();
        if ni.is_none() {
            self.push_current(Line::error(
                "No network here. Use /connect <network> or /server <host> first.",
            ));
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
            None => {
                if self.selected == Selection::Test {
                    self.test = None;
                    self.set_selection(Selection::Status);
                }
            }
            Some((ni, 0)) => {
                self.quit_now(ni, None);
                self.networks.remove(ni);
                self.set_selection(Selection::Status);
            }
            Some((ni, bi)) => {
                let net = &mut self.networks[ni];
                let target = net.buffers[bi].target.clone();
                let cm = net.conn.state().casemapping();
                net.rejoin.retain(|(c, _)| !cm.eq(c, &target));
                let buf = &net.buffers[bi];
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

    /// Handlers for the app actions in `actions.rs`.
    fn register_actions(
        &self,
        el: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        // Most actions only touch state and need a re-render afterwards.
        fn run<A: gpui::Action>(
            cx: &mut Context<Workspace>,
            f: impl Fn(&mut Workspace, &A, &mut Window, &mut Context<Workspace>) + 'static,
        ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
            cx.listener(move |this, a: &A, window, cx| {
                f(this, a, window, cx);
                cx.notify();
            })
        }
        el.on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::history_prev))
            .on_action(cx.listener(Self::history_next))
            .on_action(cx.listener(Self::complete))
            .on_action(run(cx, |this, _: &NextBuffer, _, cx| this.cycle(1, cx)))
            .on_action(run(cx, |this, _: &PrevBuffer, _, cx| this.cycle(-1, cx)))
            .on_action(run(cx, |this, a: &SwitchToBuffer, _, cx| {
                if let Some(sel) = this.entries().get(a.index) {
                    this.select(sel.clone(), cx);
                }
            }))
            .on_action(run(cx, |this, _: &JumpToActivity, _, cx| {
                this.jump_to_activity(cx)
            }))
            .on_action(run(cx, |this, _: &CloseBuffer, _, cx| {
                this.close_current(cx)
            }))
            .on_action(run(cx, |this, _: &ClearBuffer, _, _| {
                this.current_buffer_mut().clear()
            }))
            .on_action(run(cx, |this, _: &input::Copy, _, cx| {
                this.copy_selection(cx)
            }))
            .on_action(run(cx, |this, _: &ResetMarker, _, _| this.reset_marker()))
            .on_action(run(cx, |this, _: &JumpToMarker, _, _| {
                this.jump_to_marker()
            }))
            .on_action(run(cx, |this, _: &CopySelection, _, cx| {
                this.copy_selection(cx)
            }))
            .on_action(run(cx, |_, a: &OpenUrl, _, cx| cx.open_url(&a.url)))
            .on_action(run(cx, |this, a: &OpenChannel, _, cx| {
                this.open_channel(&a.name, cx)
            }))
            .on_action(run(cx, |this, _: &ClearSelection, _, cx| {
                this.clear_selection(cx)
            }))
            .on_action(run(cx, |this, _: &ScrollPageUp, _, cx| {
                this.scroll(Scroll::Pages(-1), cx)
            }))
            .on_action(run(cx, |this, _: &ScrollPageDown, _, cx| {
                this.scroll(Scroll::Pages(1), cx)
            }))
            .on_action(run(cx, |this, _: &ScrollLineUp, _, cx| {
                this.scroll(Scroll::Lines(-1), cx)
            }))
            .on_action(run(cx, |this, _: &ScrollLineDown, _, cx| {
                this.scroll(Scroll::Lines(1), cx)
            }))
            .on_action(run(cx, |this, _: &ScrollToTop, _, cx| {
                this.scroll(Scroll::Top, cx)
            }))
            .on_action(run(cx, |this, _: &ScrollToBottom, _, cx| {
                this.scroll(Scroll::Bottom, cx)
            }))
            .on_action(run(cx, |this, _: &NewConnection, window, cx| {
                this.set_input("/server ", window, cx)
            }))
            .on_action(run(cx, |this, _: &Reconnect, _, cx| {
                this.reconnect(None, cx)
            }))
            .on_action(run(cx, |this, _: &Disconnect, _, cx| {
                this.disconnect(None, cx)
            }))
            .on_action(run(cx, |this, _: &ShowRawLog, _, _| this.show_raw_log()))
            .on_action(run(cx, |this, _: &ListNetworks, _, _| this.list_networks()))
            .on_action(run(cx, |this, _: &ReloadConfig, _, _| this.reload_config()))
            .on_action(run(cx, |this, _: &OpenConfigFolder, _, cx| {
                this.open_config_folder(cx)
            }))
            .on_action(run(cx, |this, _: &ToggleUserList, _, _| {
                this.show_userlist = !this.show_userlist
            }))
            .on_action(run(cx, |_, _: &ToggleFullscreen, window, _| {
                window.toggle_fullscreen()
            }))
            .on_action(run(cx, |this, _: &ShowHelp, _, _| this.show_help()))
            .on_action(run(cx, |this, _: &ShowTestBuffer, _, _| {
                this.show_test_buffer()
            }))
            .on_action(run(cx, |this, _: &About, _, _| {
                this.push_current(Line::event(format!(
                    "sanirc {} — an IRC client built with GPUI.",
                    env!("CARGO_PKG_VERSION")
                )))
            }))
            .on_action(run(cx, |this, _: &ToggleMenuBar, _, _| {
                this.show_menubar = !this.show_menubar
            }))
            .on_action(run(cx, |this, a: &OpenMenuBar, window, cx| {
                if a.index < MENU_BAR.len() {
                    this.open_bar_menu(a.index, true, window, cx)
                }
            }))
            .on_action(run(cx, |this, a: &RunCommand, _, cx| {
                for line in a.command.lines() {
                    this.execute(line, cx);
                }
            }))
            .on_action(run(cx, |this, a: &InsertText, window, cx| {
                this.input.update(cx, |i, cx| i.insert(&a.text, cx));
                this.focus_input(window, cx);
            }))
            .on_action(run(cx, |_, a: &CopyText, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(a.text.clone()))
            }))
            .on_action(run(cx, |this, a: &SetInput, window, cx| {
                this.set_input(&a.text, window, cx)
            }))
            .on_action(cx.listener(Self::quit))
    }

    fn quit(&mut self, _: &Quit, _window: &mut Window, cx: &mut Context<Self>) {
        for ni in 0..self.networks.len() {
            self.quit_now(ni, None);
        }
        cx.quit();
    }

    // ---------------------------------------------------------------- menus

    fn open_menu(
        &mut self,
        items: Vec<MenuItem>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PopupMenu> {
        let menu = cx.new(|cx| PopupMenu::new(items, cx));
        let events = cx.subscribe_in(&menu, window, |this, _, ev: &MenuEvent, window, cx| {
            match ev {
                MenuEvent::Dismiss => this.close_menu(window, cx),
                MenuEvent::Neighbor(delta) => {
                    if let Some(i) = this.menu.as_ref().and_then(|m| m.bar) {
                        let n = MENU_BAR.len() as isize;
                        let next = (i as isize + delta).rem_euclid(n) as usize;
                        this.open_bar_menu(next, true, window, cx);
                    }
                }
                MenuEvent::Activate(action) => {
                    let action = action.boxed_clone();
                    // Focus goes back to the input first, so the action is
                    // dispatched from there and reaches the workspace.
                    this.close_menu(window, cx);
                    window.dispatch_action(action, cx);
                }
            }
        });
        window.focus(&menu.focus_handle(cx));
        self.menu = Some(OpenMenu {
            menu: menu.clone(),
            position,
            bar: None,
            _events: events,
        });
        cx.notify();
        menu
    }

    /// Open menu bar menu `index` below its title. `keyboard`: highlight the
    /// first item, as when opened with Alt+letter, F10 or the arrow keys.
    fn open_bar_menu(
        &mut self,
        index: usize,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self.bar_titles.borrow()[index];
        let position = if self.show_menubar && title.size.width > px(0.) {
            title.bottom_left()
        } else {
            point(px(4.), px(4.))
        };
        let items = self.bar_menu(index, cx);
        // Replace any open menu without moving focus back to the input.
        self.menu = None;
        let menu = self.open_menu(items, position, window, cx);
        if keyboard {
            menu.update(cx, |m, cx| m.select_first(cx));
        }
        if let Some(open) = &mut self.menu {
            open.bar = Some(index);
        }
    }

    /// The menu bar title under `pos`, if any.
    fn bar_title_at(&self, pos: Point<Pixels>) -> Option<usize> {
        if !self.show_menubar {
            return None;
        }
        self.bar_titles
            .borrow()
            .iter()
            .position(|b| b.contains(&pos))
    }

    fn backdrop_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open_bar = self.menu.as_ref().and_then(|m| m.bar);
        match self.bar_title_at(ev.position) {
            // Clicking another title switches menus; the open one's closes it.
            Some(i) if open_bar.is_some() && open_bar != Some(i) => {
                self.open_bar_menu(i, false, window, cx)
            }
            Some(i) if open_bar.is_none() && ev.button == MouseButton::Left => {
                self.close_menu(window, cx);
                self.open_bar_menu(i, false, window, cx)
            }
            _ => self.close_menu(window, cx),
        }
    }

    /// With a menu bar menu open, hovering another title opens that one.
    fn backdrop_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open_bar) = self.menu.as_ref().and_then(|m| m.bar) else {
            return;
        };
        if let Some(i) = self.bar_title_at(ev.position)
            && i != open_bar
        {
            self.open_bar_menu(i, false, window, cx);
        }
    }

    fn render_menubar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open_bar = self.menu.as_ref().and_then(|m| m.bar);
        div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .px_1()
            .py(px(2.))
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .children(MENU_BAR.iter().enumerate().map(|(i, (name, _))| {
                let titles = self.bar_titles.clone();
                let (first, rest) = name.split_at(1);
                div()
                    .id(("menubar", i))
                    .relative()
                    .flex()
                    .flex_row()
                    .px_2()
                    .py(px(1.))
                    .rounded_sm()
                    .when(open_bar == Some(i), |d| d.bg(theme::selection()))
                    .hover(|s| s.bg(theme::selection()))
                    .child(div().underline().child(first.to_string()))
                    .child(rest.to_string())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.open_bar_menu(i, false, window, cx)
                        }),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| titles.borrow_mut()[i] = bounds,
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
            }))
    }

    /// Contents of menu bar menu `index`, reflecting the current state.
    fn bar_menu(&self, index: usize, cx: &App) -> Vec<MenuItem> {
        let net = self.current_net().map(|ni| &self.networks[ni]);
        let online = net.is_some_and(Network::is_online);
        let run = |command: String| RunCommand { command };
        match index {
            0 => {
                let networks: Vec<MenuItem> = self
                    .config
                    .networks
                    .networks
                    .iter()
                    .map(|e| MenuItem::action(e.name.clone(), run(format!("/connect {}", e.name))))
                    .collect();
                let connect = if networks.is_empty() {
                    MenuItem::submenu(
                        "Connect",
                        vec![
                            MenuItem::action("No networks configured", ListNetworks).disabled(true),
                        ],
                    )
                } else {
                    MenuItem::submenu("Connect", networks)
                };
                vec![
                    connect,
                    MenuItem::action("New connection…", NewConnection),
                    MenuItem::separator(),
                    MenuItem::action("Networks", ListNetworks),
                    MenuItem::action("Reload configuration", ReloadConfig),
                    MenuItem::action("Open configuration folder", OpenConfigFolder)
                        .disabled(self.paths.is_none()),
                    MenuItem::separator(),
                    MenuItem::action("Quit", Quit),
                ]
            }
            1 => {
                let busy =
                    net.is_some_and(|n| n.is_online() || n.connecting || n.reconnect.is_some());
                vec![
                    MenuItem::action("Reconnect", Reconnect).disabled(net.is_none()),
                    MenuItem::action("Disconnect", Disconnect).disabled(!busy),
                    MenuItem::action("Raw log", ShowRawLog).disabled(net.is_none()),
                    MenuItem::separator(),
                    MenuItem::action(
                        "Join channel…",
                        SetInput {
                            text: "/join #".into(),
                        },
                    )
                    .disabled(!online),
                    MenuItem::action(
                        "Change nick…",
                        SetInput {
                            text: "/nick ".into(),
                        },
                    ),
                    MenuItem::separator(),
                    MenuItem::action("List networks", ListNetworks),
                ]
            }
            2 => {
                let buf = self.current_buffer();
                let channel = buf.kind == BufferKind::Channel;
                let has_selection =
                    buf.selection.is_some() || !self.input.read(cx).text().is_empty();
                let mut items = vec![
                    MenuItem::action("Copy", input::Copy).disabled(!has_selection),
                    MenuItem::separator(),
                    MenuItem::action("Next buffer", NextBuffer),
                    MenuItem::action("Previous buffer", PrevBuffer),
                    MenuItem::action("Jump to activity", JumpToActivity),
                    MenuItem::separator(),
                    MenuItem::action("Jump to marker", JumpToMarker).disabled(buf.marker.is_none()),
                    MenuItem::action("Reset marker", ResetMarker).disabled(buf.marker.is_none()),
                    MenuItem::separator(),
                ];
                if channel {
                    let name = net.map(|n| n.decode(&buf.target)).unwrap_or_default();
                    items.push(if buf.joined {
                        MenuItem::action("Part", run(format!("/part {name}")))
                    } else {
                        MenuItem::action("Rejoin", run(format!("/join {name}"))).disabled(!online)
                    });
                    items.push(
                        MenuItem::action(
                            "Set topic…",
                            SetInput {
                                text: "/topic ".into(),
                            },
                        )
                        .disabled(!buf.joined),
                    );
                    items.push(MenuItem::separator());
                }
                items.extend([
                    MenuItem::action("Clear", ClearBuffer),
                    MenuItem::action("Close", CloseBuffer).disabled(self.current().is_none()),
                ]);
                items
            }
            3 => vec![
                MenuItem::action("Menu bar", ToggleMenuBar).checked(self.show_menubar),
                MenuItem::action("User list", ToggleUserList).checked(self.show_userlist),
                MenuItem::action("Fullscreen", ToggleFullscreen),
                MenuItem::separator(),
                MenuItem::action("Scroll to top", ScrollToTop),
                MenuItem::action("Scroll to bottom", ScrollToBottom),
            ],
            _ => vec![
                MenuItem::action("Commands", ShowHelp),
                MenuItem::action("Test buffer", ShowTestBuffer),
                MenuItem::separator(),
                MenuItem::action("About sanirc", About),
            ],
        }
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            self.focus_input(window, cx);
            cx.notify();
        }
    }

    /// The open menu over a transparent backdrop that closes it on any click
    /// outside and keeps that click from reaching the UI underneath.
    fn render_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.menu.as_ref()?;
        let size = window.viewport_size();
        Some(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("menu-backdrop")
                        .w(size.width)
                        .h(size.height)
                        .occlude()
                        .on_any_mouse_down(cx.listener(Self::backdrop_mouse_down))
                        .on_mouse_move(cx.listener(Self::backdrop_mouse_move))
                        .child(
                            anchored()
                                .position(open.position)
                                .snap_to_window_with_margin(px(4.))
                                .child(open.menu.clone()),
                        ),
                ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// Context menu for the selected buffer.
    fn buffer_menu(&self) -> Vec<MenuItem> {
        let clear = || MenuItem::action("Clear", ClearBuffer);
        if self.selected == Selection::Test {
            return vec![
                MenuItem::action("Refill", ShowTestBuffer),
                clear(),
                MenuItem::separator(),
                MenuItem::action("Close", CloseBuffer),
            ];
        }
        let Some((ni, bi)) = self.current() else {
            return vec![
                MenuItem::action("Networks", ListNetworks),
                MenuItem::action("Reload configuration", ReloadConfig),
                MenuItem::action("Open configuration folder", OpenConfigFolder),
                MenuItem::separator(),
                clear(),
            ];
        };
        let net = &self.networks[ni];
        let b = &net.buffers[bi];
        let online = net.is_online();
        let run = |command: String| RunCommand { command };
        let mut items = match b.kind {
            BufferKind::Server => {
                let busy = online || net.connecting || net.reconnect.is_some();
                return vec![
                    MenuItem::action("Reconnect", Reconnect),
                    MenuItem::action("Disconnect", Disconnect).disabled(!busy),
                    MenuItem::action("Raw log", ShowRawLog),
                    MenuItem::separator(),
                    MenuItem::action(
                        "Join channel…",
                        SetInput {
                            text: "/join #".into(),
                        },
                    )
                    .disabled(!online),
                    clear(),
                    MenuItem::separator(),
                    MenuItem::action("Close network", CloseBuffer),
                ];
            }
            BufferKind::Channel => {
                let name = net.decode(&b.target);
                vec![
                    if b.joined {
                        MenuItem::action("Part", run(format!("/part {name}")))
                    } else {
                        MenuItem::action("Rejoin", run(format!("/join {name}"))).disabled(!online)
                    },
                    MenuItem::action(
                        "Set topic…",
                        SetInput {
                            text: "/topic ".into(),
                        },
                    )
                    .disabled(!b.joined),
                ]
            }
            BufferKind::Query => {
                let nick = net.decode(&b.target);
                vec![MenuItem::action("Whois", run(format!("/whois {nick}"))).disabled(!online)]
            }
            BufferKind::Raw | BufferKind::Status => Vec::new(),
        };
        items.extend([
            clear(),
            MenuItem::separator(),
            MenuItem::action("Close", CloseBuffer),
        ]);
        items
    }

    /// Context menu for a nick in the user list of the selected channel.
    fn nick_menu(&self, nick: &str, mask: Option<&str>, cx: &App) -> Vec<MenuItem> {
        let run = |command: String| RunCommand { command };
        let mut items = vec![
            MenuItem::action("Open query", run(format!("/query {nick}"))),
            MenuItem::action("Whois", run(format!("/whois {nick}"))),
            MenuItem::action(
                "Mention",
                InsertText {
                    text: if self.input.read(cx).text().is_empty() {
                        format!("{nick}: ")
                    } else {
                        nick.to_string()
                    },
                },
            ),
            MenuItem::separator(),
            MenuItem::action(
                "Copy nick",
                CopyText {
                    text: nick.to_string(),
                },
            ),
        ];
        if let Some(mask) = mask {
            items.push(MenuItem::action(
                "Copy hostmask",
                CopyText {
                    text: mask.to_string(),
                },
            ));
        }
        items.push(MenuItem::separator());
        items.push(MenuItem::submenu(
            "CTCP",
            ["Version", "Ping", "Time"]
                .into_iter()
                .map(|c| {
                    MenuItem::action(c, run(format!("/ctcp {nick} {}", c.to_ascii_uppercase())))
                })
                .collect(),
        ));

        if let Some((ni, bi)) = self.current()
            && self.networks[ni].buffers[bi].kind == BufferKind::Channel
        {
            let net = &self.networks[ni];
            let chan = net.decode(&net.buffers[bi].target);
            let st = net.conn.state();
            let own = &st.nick;
            let can_op = st
                .members(&net.buffers[bi].target)
                .into_iter()
                .find(|(u, _)| net.same_name(&u.nick, own))
                .is_some_and(|(_, m)| m.modes.iter().any(|x| b"qaoh".contains(x)));
            let ban = match mask.and_then(|m| m.split_once('@')) {
                Some((_, host)) => format!("*!*@{host}"),
                None => format!("{nick}!*@*"),
            };
            let mode = |flag: &str| run(format!("/quote MODE {chan} {flag} {nick}"));
            items.push(
                MenuItem::submenu(
                    "Operator",
                    vec![
                        MenuItem::action("Op", mode("+o")),
                        MenuItem::action("Deop", mode("-o")),
                        MenuItem::action("Voice", mode("+v")),
                        MenuItem::action("Devoice", mode("-v")),
                        MenuItem::separator(),
                        MenuItem::action("Kick", run(format!("/quote KICK {chan} {nick}"))),
                        MenuItem::action("Ban", run(format!("/quote MODE {chan} +b {ban}"))),
                        MenuItem::action(
                            "Kick and ban",
                            run(format!(
                                "/quote MODE {chan} +b {ban}\n/quote KICK {chan} {nick}"
                            )),
                        ),
                    ],
                )
                .disabled(!can_op),
            );
        }
        items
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
        if let Some(test) = &self.test {
            items.push(self.sidebar_item(
                ix,
                Selection::Test,
                test.title.clone(),
                1,
                test.activity,
                true,
                cx,
            ));
            ix += 1;
        }
        for (ni, net) in self.networks.iter().enumerate() {
            for (bi, b) in net.buffers.iter().enumerate() {
                let (label, indent, active) = if bi == 0 {
                    (net.label(), 0, net.is_online())
                } else {
                    let active = match b.kind {
                        BufferKind::Channel => b.joined,
                        BufferKind::Raw => net.is_online(),
                        _ => true,
                    };
                    (b.title.clone(), 1, active)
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
            .on_click({
                let sel = sel.clone();
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.select(sel.clone(), cx);
                    this.focus_input(window, cx);
                })
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.select(sel.clone(), cx);
                    let items = this.buffer_menu();
                    this.open_menu(items, ev.position, window, cx);
                }),
            )
            .into_any_element()
    }

    /// Title, topic and lag of the selected buffer.
    fn buffer_info(&self) -> gpui::Div {
        let (title, topic, lag) = match self.current() {
            None => (self.current_buffer().title.clone(), String::new(), None),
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
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_3()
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

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(HEADER_HEIGHT))
            .px_3()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(self.buffer_info())
            .on_mouse_down(MouseButton::Right, cx.listener(Self::header_context_menu))
    }

    fn render_line(
        &mut self,
        ix: usize,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let buf = self.current_buffer();
        let Some(line) = buf.lines.get(ix) else {
            return div().into_any_element();
        };
        let id = buf.line_id(ix);
        let span = buf
            .selection
            .as_ref()
            .and_then(|s| s.span(id, line.body.len()));
        let whole = span.as_ref().is_some_and(|s| s.whole);
        let marker = buf.marker == Some(id);
        let text_color = match line.kind {
            LineKind::Event => theme::dim(),
            LineKind::Raw => theme::text(),
            LineKind::Error => theme::error(),
            _ => theme::text(),
        };
        // A nick in the left column gets its nick colour.
        let prefix_color = line
            .prefix_color
            .unwrap_or_else(|| match line.prefix.first_nick() {
                Some(nick) => theme::nick_color(nick.as_bytes()),
                None => match line.kind {
                    LineKind::Error => theme::error(),
                    LineKind::Event => theme::dim(),
                    _ => theme::text(),
                },
            });
        let hover_link = self.hover_link == Some(id);
        let text = styled_text(&line.body, text_color, span.map(|s| s.text), window);
        let layout = text.layout().clone();
        let hits = self.hits.clone();
        let selected_bg = |d: gpui::Div| d.when(whole, |d| d.bg(theme::text_selection()));
        div()
            .relative()
            .flex()
            .flex_row()
            .w_full()
            .gap_2()
            .px_3()
            .py(px(1.))
            .cursor(if hover_link {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .when(line.highlight, |d| d.bg(theme::highlight_bg()))
            .child(selected_bg(
                div()
                    .flex_none()
                    .text_color(theme::dim())
                    .child(line.time_text()),
            ))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .w(px(120.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(prefix_color)
                    .child(selected_bg(div()).child(line.prefix.text().to_string())),
            )
            .child(div().flex_1().min_w_0().text_color(text_color).child(text))
            .when(marker, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(1.))
                        .bg(theme::marker()),
                )
            })
            // Records where this line was painted, for hit testing.
            .child(
                canvas(
                    move |row, _, _| {
                        hits.borrow_mut().push(Hit {
                            line: id,
                            row,
                            text: layout,
                        })
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .into_any_element()
    }

    fn render_userlist(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.show_userlist {
            return None;
        }
        let (ni, bi) = self.current()?;
        let members = {
            let net = &self.networks[ni];
            let b = &net.buffers[bi];
            if b.kind != BufferKind::Channel || !b.joined {
                return None;
            }
            let st = net.conn.state();
            let prefix = st.isupport.prefix();
            let mut members: Vec<(usize, String, UserRow)> = st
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
                    let mask = match (&u.user, &u.host) {
                        (Some(user), Some(host)) => {
                            Some(format!("{nick}!{}@{}", net.decode(user), net.decode(host)))
                        }
                        _ => None,
                    };
                    let row = UserRow {
                        display: format!("{sym}{nick}").into(),
                        color: theme::nick_color(&u.nick),
                        nick,
                        mask,
                    };
                    (rank, row.nick.to_lowercase(), row)
                })
                .collect();
            members.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            members
        };
        self.userlist = members.into_iter().map(|(_, _, row)| row).collect();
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
                    // Same height as the title row beside it.
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(HEADER_HEIGHT))
                        .px_3()
                        .border_b_1()
                        .border_color(theme::border())
                        .text_color(theme::dim())
                        .child(format!("{count} users")),
                )
                .child(
                    uniform_list(
                        "userlist",
                        count,
                        cx.processor(|this, range: Range<usize>, _window, cx| {
                            range
                                .filter_map(|i| this.userlist.get(i))
                                .map(|row| {
                                    let nick = row.nick.clone();
                                    let mask = row.mask.clone();
                                    div()
                                        .px_3()
                                        .truncate()
                                        .text_color(row.color)
                                        .hover(|s| s.bg(theme::selection()))
                                        .child(row.display.clone())
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener({
                                                let nick = nick.clone();
                                                move |this, ev: &MouseDownEvent, window, cx| {
                                                    if ev.click_count == 2 {
                                                        this.execute(&format!("/query {nick}"), cx);
                                                        this.focus_input(window, cx);
                                                        cx.notify();
                                                    }
                                                }
                                            }),
                                        )
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(
                                                move |this, ev: &MouseDownEvent, window, cx| {
                                                    let items =
                                                        this.nick_menu(&nick, mask.as_deref(), cx);
                                                    this.open_menu(items, ev.position, window, cx);
                                                },
                                            ),
                                        )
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list_state = self.current_buffer().list.clone();
        let userlist = self.render_userlist(cx);
        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus_handle);
        self.register_actions(root, cx)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::background())
            .text_color(theme::text())
            .font_family(theme::font_family())
            .text_size(px(14.))
            .when(self.show_menubar, |d| d.child(self.render_menubar(cx)))
            // Buffer list on the left; to its right the title and scrollback,
            // the user list beside them, and the input line under both.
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
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .child(self.render_header(cx))
                                            .child(
                                                div()
                                                    .relative()
                                                    .flex_1()
                                                    .min_h_0()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(Self::scrollback_mouse_down),
                                                    )
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        cx.listener(Self::scrollback_context_menu),
                                                    )
                                                    .on_mouse_move(
                                                        cx.listener(Self::scrollback_hover),
                                                    )
                                                    .child(self.scrollback_overlay(cx))
                                                    .child(
                                                        list(
                                                            list_state,
                                                            cx.processor(
                                                                |this, ix: usize, window, cx| {
                                                                    this.render_line(ix, window, cx)
                                                                },
                                                            ),
                                                        )
                                                        .size_full(),
                                                    ),
                                            ),
                                    )
                                    .children(userlist),
                            )
                            .children(self.render_paste_prompt(cx))
                            .child(self.render_input_bar()),
                    ),
            )
            .children(self.render_menu(window, cx))
    }
}

/// Byte offset in a painted line's text closest to `pos`.
fn text_offset(layout: &TextLayout, plain: &str, pos: Point<Pixels>) -> usize {
    let b = layout.bounds();
    let x = pos.x.max(b.left());
    let y = pos.y.min(b.bottom() - px(1.)).max(b.top());
    let offset = if plain.contains('\n') {
        layout.index_for_position(point(x, y))
    } else {
        match layout.line_layout_for_index(0) {
            Some(line) => line
                .closest_index_for_position(point(x - b.left(), y - b.top()), layout.line_height()),
            None => Ok(0),
        }
    };
    let mut offset = offset.unwrap_or_else(|e| e).min(plain.len());
    while !plain.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// The selection unit at `pos` for the given granularity.
fn selection_unit(g: Granularity, pos: TextPos, plain: &str) -> (TextPos, TextPos) {
    match g {
        Granularity::Char => (pos, pos),
        Granularity::Word => {
            let r = selection::word_at(plain, pos.offset);
            (
                TextPos::new(pos.line, r.start),
                TextPos::new(pos.line, r.end),
            )
        }
        Granularity::Line => (TextPos::new(pos.line, 0), TextPos::new(pos.line + 1, 0)),
    }
}

/// GPUI text for a line body: formatting styles, link styling, and the
/// selection background over `selected`.
fn styled_text(
    text: &RichText,
    base: Hsla,
    selected: Option<Range<usize>>,
    window: &Window,
) -> StyledText {
    if text.is_empty() {
        return StyledText::new(SharedString::default());
    }
    let font = window.text_style().font();
    let sel = selected.unwrap_or(0..0);
    let runs = text
        .runs()
        .flat_map(|(range, style, inline)| {
            let run = text_run(style, inline, base, &font);
            // Split the run where the selection starts and ends.
            let mut cuts = [
                range.start,
                sel.start.clamp(range.start, range.end),
                sel.end.clamp(range.start, range.end),
                range.end,
            ];
            cuts.sort_unstable();
            cuts.windows(2)
                .filter(|w| w[1] > w[0])
                .map(|w| {
                    let mut part = run.clone();
                    part.len = w[1] - w[0];
                    if w[0] >= sel.start && w[1] <= sel.end {
                        part.background_color = Some(theme::text_selection());
                    }
                    part
                })
                .collect::<Vec<_>>()
        })
        .collect();
    StyledText::new(SharedString::from(text.text().to_string())).with_runs(runs)
}

/// One styled run: IRC formatting, plus link styling for links and channels.
fn text_run(style: &Style, inline: &Inline, base: Hsla, font: &gpui::Font) -> TextRun {
    let color_of = |c: Color| match c {
        Color::Palette(n) => theme::irc_color(n),
        Color::Rgb(v) => Some(theme::rgb_color(v)),
    };
    let mut f = font.clone();
    if style.bold {
        f.weight = FontWeight::BOLD;
    }
    if style.italic {
        f.style = FontStyle::Italic;
    }
    let mut fg = style.fg.and_then(color_of);
    let mut bg = style.bg.and_then(color_of);
    if style.reverse {
        std::mem::swap(&mut fg, &mut bg);
        fg = fg.or(Some(theme::background()));
        bg = bg.or(Some(base));
    }
    let link = matches!(inline, Inline::Link { .. } | Inline::Channel { .. });
    let underline = UnderlineStyle {
        thickness: px(1.),
        color: None,
        wavy: false,
    };
    TextRun {
        len: 0,
        font: f,
        color: if link {
            theme::link()
        } else {
            fg.unwrap_or(base)
        },
        background_color: bg,
        underline: (style.underline || link).then_some(underline),
        strikethrough: style.strikethrough.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: None,
        }),
    }
}

/// `s` shortened to `max` characters with an ellipsis, for menu headers.
fn truncate_label(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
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
