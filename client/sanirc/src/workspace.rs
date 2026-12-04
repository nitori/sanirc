//! The main window: buffer list, scrollback, user list and input line.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context,
    CursorStyle, DispatchPhase, Entity, FocusHandle, Focusable, FontStyle, FontWeight,
    HitboxBehavior, Hsla, ListOffset, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollWheelEvent, SharedString, StrikethroughStyle, StyledText,
    Subscription, Task, TextLayout, TextRun, UnderlineStyle, Window, anchored, canvas, deferred,
    div, ease_in_out, hsla, list, point, prelude::*, px, relative, uniform_list,
};
use sanirc_client::proto::formatting::{self, Color};
use sanirc_client::{ClientCommand, Connection, CtcpConfig, Event, Typing};
use sanirc_config::{
    BanType, CHAT_KEEP_DAYS, CHAT_MAX_SIZE, CTCP_FLOOD_COUNT, CTCP_FLOOD_SECONDS, Config,
    JoinPartMode, Layout, NetworkEntry, NetworkSession, Pane, Paths, PortableError, RAW_KEEP_DAYS,
    RAW_MAX_SIZE, Secrets, Server, Session, StsPolicies, VersionReply, certs, edit_channels,
    edit_networks,
};
use sanirc_log::{HistoryRow, LogConfig, Logger, Record, Rotation, chat_line, renamed_from_line};
use sanirc_net::{ClientCert, TlsMode, TransportEvent};
use sanirc_text::{Inline, RichText, Style, Templates, TextEvent, passes, runs};

use crate::actions::*;
use crate::banmask;
use crate::buffer::{Activity, Buffer, BufferKind, Delivery, Line, LineKind};
use crate::dialog::{DialogEvent, DialogHost, DialogSpec, Outcome};
use crate::input::{self, InputEvent, TextInput};
use crate::menu::{MenuEvent, MenuItem, PopupMenu};
use crate::network::{self, Network, NetworkSpec, RAW_TARGET};
use crate::passwords::{PasswordEvent, PasswordStore};
use crate::replay;
use crate::router::{self, Action};
use crate::scrollbar::{self, Metrics, Thumb};
use crate::selection::{self, CopyLine, Granularity, TextPos, TextSelection};
use crate::settings::{Section, SettingsEvent, SettingsPanel};
use crate::theme;
use crate::ui;
use crate::window_state::WindowMemory;

/// A row of the notify list: a nick on one network.
struct NotifyRow {
    nick: String,
    /// The network (index and label), if one is open that the entry applies to.
    network: Option<(usize, String)>,
    state: Option<network::NotifyState>,
    /// That network is connected.
    online: bool,
}

impl NotifyRow {
    /// "online since 14:02 (~bob@host)", "offline since 14:10", "unknown", …
    fn status(&self) -> String {
        let since = |t: Option<jiff::Timestamp>| {
            t.map_or_else(String::new, |t| {
                format!(" since {}", crate::buffer::format_time(t))
            })
        };
        match (&self.state, self.online) {
            (_, false) => "not connected".into(),
            (Some(s), true) => match s.online {
                Some(true) => {
                    let host = s
                        .userhost
                        .as_ref()
                        .map_or_else(String::new, |h| format!(" ({h})"));
                    format!("online{}{host}", since(s.last_online))
                }
                Some(false) => match s.last_offline {
                    Some(t) => format!("offline{}", since(Some(t))),
                    None => "offline".into(),
                },
                None => "unknown".into(),
            },
            (None, true) => "unknown".into(),
        }
    }
}

const COMMANDS: &[&str] = &[
    "ban",
    "caps",
    "clear",
    "close",
    "connect",
    "ctcp",
    "disconnect",
    "help",
    "join",
    "kick",
    "kickban",
    "me",
    "msg",
    "nctcp",
    "networks",
    "nick",
    "notice",
    "notify",
    "oper",
    "part",
    "ping",
    "query",
    "quit",
    "quote",
    "raw",
    "rawlog",
    "reconnect",
    "reload",
    "server",
    "setname",
    "settings",
    "testbuffer",
    "topic",
    "unban",
    "whois",
];
const HISTORY_MAX: usize = 500;

/// Server → Add certificate to account: NickServ takes the fingerprint of
/// the certificate this connection presented.
const ADD_CERT: &str = "/msg NickServ CERT ADD";
/// Pastes with at least this many lines ask before sending.
const PASTE_CONFIRM_LINES: usize = 3;
/// Height of the buffer title row and the user count above the user list.
const HEADER_HEIGHT: f32 = 30.;
/// The strip below the header (typing, our modes and host).
const STRIP_HEIGHT: f32 = 20.;
/// Width of the grab area on a resizable pane border.
const RESIZE_HANDLE: f32 = 6.;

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
    /// STS policies learned from servers (`state/sts.toml`).
    sts: StsPolicies,
    /// `state/sts.toml` could not be read; don't overwrite it.
    sts_broken: bool,
    /// The password store in use, and its dialogs.
    passwords: Entity<PasswordStore>,
    /// Networks that connect once the passwords are unlocked.
    waiting_for_unlock: Vec<String>,
    /// The settings overlay, while open.
    settings: Option<(Entity<SettingsPanel>, Subscription)>,
    /// Counts openings, so the fade-in replays each time.
    settings_opened: usize,
    /// The notify list view, when open: its "nick to add" field.
    notify_view: Option<Entity<TextInput>>,
    /// Modal dialogs, drawn above everything else.
    dialogs: Entity<DialogHost>,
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
    /// Every scrollback item painted in the last frame (index, bounds), hidden
    /// lines aside, for the scroll bar.
    painted: Rc<RefCell<Vec<Painted>>>,
    /// When the scroll bar shows, and its drag.
    scrollbar: scrollbar::Visibility,
    /// Repaints when the scroll bar is due to fade out.
    scrollbar_wake: Option<Task<()>>,
    /// A mouse selection drag is in progress in the scrollback.
    dragging: bool,
    show_userlist: bool,
    /// The open popup menu, if any.
    menu: Option<OpenMenu>,
    show_menubar: bool,
    /// A multi-line paste waiting for the user's choice.
    paste: Option<Vec<String>>,
    /// While a network's connect commands run: that network, whose server
    /// buffer then counts as the current buffer.
    exec_net: Option<usize>,
    /// Telling others we are typing.
    typing: crate::typing::TypingSender,
    /// When to say `paused`.
    typing_timer: Option<Task<()>>,
    /// Typing notifications queued where there was no context to send them.
    typing_flush: bool,
    /// Redraws while someone is shown typing, so lapsed entries go away.
    typing_repaint: Option<Task<()>>,
    /// Scrollback line whose link is under the mouse (pointer cursor).
    hover_link: Option<u64>,
    /// Link under the mouse button; opened if the click doesn't become a drag.
    pressed_link: Option<LinkTarget>,
    window_active: bool,
    _subscriptions: Vec<Subscription>,
    /// Where the menu bar titles were painted.
    bar_titles: Rc<RefCell<[Bounds<Pixels>; MENU_BAR.len()]>>,
    /// The window's saved state (`state/window.toml`); pane widths go back
    /// into it after a resize.
    window_memory: WindowMemory,
    /// Widths of the sidebar, user list and nick column.
    layout: Layout,
    /// A pane border being dragged.
    resizing: Option<Resize>,
    /// Writes chat logs, the raw log and the history (none without a directory).
    logger: Option<Logger>,
    /// Channels and queries open at the last exit (`state/session.toml`);
    /// reopened when their network opens, rewritten on exit.
    session: Session,
    /// Logs flushed and session saved; the app is quitting.
    shut_down: bool,
}

/// A pane border drag in progress.
struct Resize {
    pane: Pane,
    start_x: Pixels,
    start_width: f32,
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

/// A scrollback item painted in the last frame: its index and bounds.
type Painted = (usize, Bounds<Pixels>);

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Workspace {
    pub fn new(
        paths: Option<Paths>,
        portable_error: Option<PortableError>,
        window_memory: WindowMemory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new("Type a message or /command", cx));
        let dialogs = cx.new(DialogHost::new);
        let passwords = {
            let (dialogs, handle) = (dialogs.clone(), window.window_handle());
            cx.new(|_| PasswordStore::new(dialogs, handle))
        };
        let subscriptions = vec![
            cx.subscribe_in(
                &dialogs,
                window,
                |this, _, ev: &DialogEvent, window, cx| match ev {
                    DialogEvent::Closed => this.focus_input(window, cx),
                },
            ),
            cx.subscribe(&passwords, |this, _, ev: &PasswordEvent, cx| match ev {
                PasswordEvent::Unlocked => this.connect_waiting(cx),
                PasswordEvent::Changed => cx.notify(),
            }),
            cx.subscribe_in(
                &input,
                window,
                |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::Changed => this.on_input_changed(cx),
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
            sts: StsPolicies::default(),
            sts_broken: false,
            passwords,
            waiting_for_unlock: Vec::new(),
            settings: None,
            settings_opened: 0,
            notify_view: None,
            dialogs,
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
            painted: Rc::default(),
            scrollbar: scrollbar::Visibility::default(),
            scrollbar_wake: None,
            dragging: false,
            show_userlist: true,
            menu: None,
            show_menubar: true,
            paste: None,
            exec_net: None,
            typing: Default::default(),
            typing_timer: None,
            typing_flush: false,
            typing_repaint: None,
            hover_link: None,
            pressed_link: None,
            window_active: true,
            _subscriptions: subscriptions,
            bar_titles: Rc::default(),
            layout: window_memory.layout(),
            window_memory,
            resizing: None,
            logger: None,
            session: Session::default(),
            shut_down: false,
        };
        if let Some(paths) = &ws.paths {
            ws.session = Session::load(&paths.session());
        }
        // Closing the window quits: flush the logs and save the session first,
        // while the networks are still there. Then quit the app directly
        // instead of letting the window close first: on Windows, GPUI would
        // otherwise run a deferred activation callback for the removed window
        // and destroy an already destroyed handle, logging errors on every exit.
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |ws, cx| {
                for ni in 0..ws.networks.len() {
                    ws.quit_now(ni, None);
                    ws.drive(ni, cx);
                }
                ws.shutdown();
            })
            .ok();
            cx.quit();
            false
        });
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
            None => match &portable_error {
                Some(e) => ws.status_line(Line::error(format!(
                    "{e} Running with defaults; nothing is saved."
                ))),
                None => ws.status_line(Line::error(
                    "No configuration directory found; set SANIRC_CONFIG_DIR. Using defaults.",
                )),
            },
        }
        // No network is open yet, so loading the config reads no passwords;
        // it names the password store to open.
        ws.load_config(cx);
        let (paths, store) = (ws.paths.clone(), ws.config.settings.secrets.store);
        ws.passwords
            .update(cx, |p, cx| p.configure(paths, store, cx));
        ws.load_sts();
        ws.networks_hint();
        // Unlock (if the encrypted store is locked) and report passwords left
        // in another store. Comes after a portable error, if any, in the queue.
        let names = ws.network_names();
        ws.passwords.update(cx, |p, cx| p.start(names, cx));
        if let Some(e) = portable_error {
            let spec = DialogSpec::new(
                "The portable folder can't be used",
                format!("{e}\n\nsanirc can run with default settings, but nothing will be saved."),
            )
            .default_button("quit", "Quit")
            .cancel_button("continue", "Continue without saving");
            ws.dialogs.update(cx, |d, cx| {
                d.open(
                    spec,
                    |id, _, _, cx| {
                        if id == "quit" {
                            cx.quit();
                        }
                        Outcome::Close
                    },
                    window,
                    cx,
                )
            });
        }
        ws
    }

    // ------------------------------------------------------------- settings

    /// Open the settings overlay at `section`, or move the open one there.
    fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((panel, _)) = &self.settings {
            panel.update(cx, |p, cx| p.go(section, window, cx));
            return;
        }
        let paths = self.paths.clone();
        let config = self.config.clone();
        let nick = self.default_nick.clone();
        let passwords = self.passwords.clone();
        let panel =
            cx.new(|cx| SettingsPanel::new(paths, config, nick, passwords, section, window, cx));
        let events = cx.subscribe_in(&panel, window, |this, _, ev: &SettingsEvent, window, cx| {
            match ev {
                SettingsEvent::Close => {
                    this.settings = None;
                    this.focus_input(window, cx);
                }
                SettingsEvent::Saved => this.load_config(cx),
                SettingsEvent::NetworkRenamed { old, new } => this.network_renamed(old, new),
            }
            cx.notify();
        });
        window.focus(&panel.focus_handle(cx));
        self.settings = Some((panel, events));
        self.settings_opened += 1;
        cx.notify();
    }

    /// The Networks page: the current network's, else the first one's.
    fn open_network_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .current_net()
            .and_then(|ni| self.networks[ni].spec.name.clone());
        let section = current
            .or_else(|| {
                self.config
                    .networks
                    .networks
                    .first()
                    .map(|n| n.name.clone())
            })
            .map_or(Section::NewNetwork, Section::Network);
        self.open_settings(section, window, cx);
    }

    /// The overlay: a dimmed backdrop over the whole window, the panel centred
    /// on it, fading in.
    fn render_settings(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (panel, _) = self.settings.as_ref()?;
        let fade = Animation::new(Duration::from_millis(150)).with_easing(ease_in_out);
        Some(
            div()
                .id("settings-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(hsla(0., 0., 0., 0.5))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        if let Some((panel, _)) = &this.settings {
                            panel.update(cx, |p, cx| p.request_close(window, cx));
                        }
                    }),
                )
                .child(
                    div()
                        .id("settings-frame")
                        .w_full()
                        .max_w(px(1024.))
                        .h(relative(0.85))
                        .mx_4()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(panel.clone()),
                )
                .with_animation(("settings-fade", self.settings_opened), fade, |el, t| {
                    el.opacity(t)
                })
                .into_any_element(),
        )
    }

    fn load_sts(&mut self) {
        let Some(path) = self.paths.as_ref().map(Paths::sts) else {
            return;
        };
        match sanirc_config::load::<StsPolicies>(&path) {
            Ok(loaded) => {
                self.sts = loaded.value;
                for w in loaded.warnings {
                    self.status_line(
                        Line::new(LineKind::Event, "warn", w).colored(theme::warning()),
                    );
                }
            }
            Err(e) => {
                self.sts_broken = true;
                for line in e.to_string().lines() {
                    self.status_line(Line::error(line));
                }
                self.status_line(Line::error(
                    "Stored STS policies are not used, and the file is left untouched.",
                ));
            }
        }
    }

    fn save_sts(&mut self) {
        if self.sts_broken {
            return;
        }
        let Some(path) = self.paths.as_ref().map(Paths::sts) else {
            return;
        };
        if let Err(e) = self.sts.save(&path, unix_now()) {
            self.status_line(Line::error(format!("Cannot save {}: {e}", path.display())));
        }
    }

    fn status_line(&mut self, line: Line) {
        let line = self.enrich(None, 0, line);
        let shown = self.selected == Selection::Status;
        let seen = shown && self.window_active && self.status.at_bottom();
        self.status.push(line, Activity::None, shown, seen);
    }

    /// (Re)read the configuration files. Open networks pick up changes on their
    /// next connection.
    fn load_config(&mut self, cx: &App) {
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
        if let Some(cfg) = self.log_config() {
            match &mut self.logger {
                Some(logger) => logger.configure(cfg),
                None => self.logger = Some(Logger::start(cfg)),
            }
        }
        let locked = self.passwords.read(cx).is_locked();
        for ni in 0..self.networks.len() {
            let Some(name) = self.networks[ni].spec.name.clone() else {
                continue;
            };
            // Its passwords can't be read now: it keeps the settings it has.
            if locked
                && self
                    .config
                    .networks
                    .find(&name)
                    .is_some_and(NetworkEntry::needs_unlock)
            {
                continue;
            }
            match self.spec_for(&name, cx) {
                Some(Ok(spec)) => self.networks[ni].spec = spec,
                Some(Err(e)) => self.push(ni, 0, Line::error(e), Activity::Highlight),
                None => {}
            }
        }
        // CTCP answers change at once, on open connections too.
        let ctcp = self.ctcp_config();
        for net in &mut self.networks {
            net.spec.client.ctcp = ctcp.clone();
            net.conn.set_ctcp(ctcp.clone());
        }
        // So do joins and parts.
        self.refresh_joinpart();
    }

    /// How CTCP requests are answered (`[ctcp]` and `[flood]`).
    fn ctcp_config(&self) -> CtcpConfig {
        let s = &self.config.settings;
        let version = match s.ctcp.version_reply {
            VersionReply::Full => Some(format!(
                "sanirc {}.{} ({})",
                env!("CARGO_PKG_VERSION_MAJOR"),
                env!("CARGO_PKG_VERSION_MINOR"),
                os_name()
            )),
            VersionReply::Minimal => Some("sanirc".into()),
            VersionReply::NoReply => None,
        };
        CtcpConfig {
            version,
            clock: s
                .ctcp
                .time_reply
                .then_some(jiff::ZonedDateTime::now as fn() -> jiff::ZonedDateTime),
            flood_count: CTCP_FLOOD_COUNT.clamp(s.flood.ctcp_count),
            flood_window: Duration::from_secs(
                CTCP_FLOOD_SECONDS.clamp(s.flood.ctcp_seconds).into(),
            ),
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
            if self.waits_for_unlock(&name, cx) {
                continue;
            }
            self.connect_named(&name, cx);
        }
    }

    /// The configured networks' names.
    /// Whose secrets the password store holds: the networks and the
    /// generated client certificates.
    fn network_names(&self) -> Vec<String> {
        self.config.secret_owners()
    }

    /// While the passwords are locked, a network whose login needs one waits:
    /// it is noted, and connects once they are unlocked
    /// (`docs/client/configuration/storage.md#unlocking`).
    fn waits_for_unlock(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let needs = self
            .config
            .networks
            .find(name)
            .is_some_and(NetworkEntry::needs_unlock);
        if !needs || !self.passwords.read(cx).is_locked() {
            return false;
        }
        if !self
            .waiting_for_unlock
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name))
        {
            self.waiting_for_unlock.push(name.to_string());
            self.status_line(
                Line::new(
                    LineKind::Event,
                    "warn",
                    format!(
                        "{name} waits for the passwords to be unlocked (Settings → Passwords)."
                    ),
                )
                .colored(theme::warning()),
            );
        }
        true
    }

    /// Connect the networks that waited for the passwords.
    fn connect_waiting(&mut self, cx: &mut Context<Self>) {
        for name in std::mem::take(&mut self.waiting_for_unlock) {
            self.connect_named(&name, cx);
        }
    }

    /// Connection settings for a configured network; `None` if there is none by that name.
    fn spec_for(&self, name: &str, cx: &App) -> Option<Result<NetworkSpec, String>> {
        let entry = self.config.networks.find(name)?;
        let secrets = self.passwords.read(cx).secrets();
        let client =
            entry.connection_config(&self.config.networks.identity, &secrets, &self.default_nick);
        let client_cert = self.client_cert_for(entry, &secrets);
        Some(client.and_then(|mut client| {
            client.notify = self.config.notify.nicks_for(Some(&entry.name));
            client.ctcp = self.ctcp_config();
            Ok(NetworkSpec {
                name: Some(entry.name.clone()),
                servers: entry.servers.clone(),
                accept_invalid_cert: entry.accept_invalid_cert,
                client_cert: client_cert?,
                client,
                reconnect: entry.reconnect,
                log: entry.log,
                restore_session: entry.restore_session,
                log_folder: entry.log_folder.clone(),
                connect_commands: entry.connect_commands.clone(),
            })
        }))
    }

    /// The network's client certificate, read from the password store or its
    /// file and checked (the key must belong to the certificate).
    fn client_cert_for(
        &self,
        entry: &NetworkEntry,
        secrets: &Secrets,
    ) -> Result<Option<ClientCert>, String> {
        let Some(id) = &entry.client_cert else {
            return Ok(None);
        };
        let cert = self.config.certs.find(id).ok_or_else(|| {
            format!(
                "{}: its client certificate is no longer in Settings → Certificates",
                entry.name
            )
        })?;
        let pem = certs::load_pem(cert, secrets).map_err(|e| format!("{}: {e}", entry.name))?;
        ClientCert::from_pem(&pem)
            .map(Some)
            .map_err(|e| format!("{}: client certificate {}: {e}", entry.name, cert.name))
    }

    fn adhoc_spec(&self, host: String, port: Option<u16>, tls: TlsMode) -> NetworkSpec {
        let mut client = self.config.networks.adhoc_config(&self.default_nick);
        client.nick = self.default_nick.clone();
        client.notify = self.config.notify.nicks_for(None);
        client.ctcp = self.ctcp_config();
        NetworkSpec {
            name: None,
            servers: vec![Server {
                host,
                port,
                tls: tls != TlsMode::Off,
            }],
            accept_invalid_cert: tls == TlsMode::Insecure,
            client_cert: None,
            client,
            reconnect: true,
            log: true,
            restore_session: None,
            log_folder: None,
            connect_commands: Vec::new(),
        }
    }

    /// Focus the input line, unless a dialog is open: it keeps the focus and
    /// hands it back when it closes.
    pub fn focus_input(&self, window: &mut Window, cx: &mut App) {
        if !self.dialogs.read(cx).is_open() {
            window.focus(&self.input.focus_handle(cx));
        }
    }

    // ------------------------------------------------------------ selection

    fn net_index(&self, id: u64) -> Option<usize> {
        self.networks.iter().position(|n| n.id == id)
    }

    fn current_net(&self) -> Option<usize> {
        if let Some(ni) = self.exec_net {
            return Some(ni);
        }
        match &self.selected {
            Selection::Status | Selection::Test => None,
            Selection::Buffer { net, .. } => self.net_index(*net),
        }
    }

    /// `(network index, buffer index)` of the selected buffer.
    fn current(&self) -> Option<(usize, usize)> {
        // Connect commands run as if typed in their network's server buffer.
        if let Some(ni) = self.exec_net {
            return Some((ni, 0));
        }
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
        // Typing here is over; sent with the next render (no context here).
        let done = self.typing.finish();
        self.queue_typing(done);
        self.selected = sel;
        self.completion = None;
        self.dragging = false;
        self.scrollbar.drag = None;
        self.hits.borrow_mut().clear();
        self.painted.borrow_mut().clear();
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
        match ni {
            Some(ni) => self.networks[ni].enrich(bi, line),
            None if line.kind == LineKind::Raw => line,
            None => {
                line.body = passes::links(line.body, b"#&");
                line
            }
        }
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
                items.extend(self.joinpart_menu(ni, bi));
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
        // Lines hidden or collapsed into a summary aren't copied.
        let found: Vec<(u64, &Line, String)> = (first..=last)
            .filter(|&id| {
                id.checked_sub(buf.first_id)
                    .is_some_and(|ix| buf.line_shown(ix as usize))
            })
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
        let painted = self.painted.clone();
        let dragging = self.dragging;
        let ws = cx.entity().downgrade();
        canvas(
            move |_, _, _| {
                hits.borrow_mut().clear();
                painted.borrow_mut().clear();
            },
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

    // -------------------------------------------------------- pane resizing

    /// The grab area on a pane border: drag to resize, double-click to reset.
    /// The caller positions it.
    fn resize_handle(&self, pane: Pane, cx: &mut Context<Self>) -> gpui::Div {
        let active = self.resizing.as_ref().is_some_and(|r| r.pane == pane);
        div()
            .w(px(RESIZE_HANDLE))
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(theme::border()))
            .when(active, |d| d.bg(theme::border()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if ev.click_count == 2 {
                        this.resizing = None;
                        this.set_pane_width(pane, pane.default_width(), cx);
                        this.finish_resize(pane);
                    } else {
                        this.resizing = Some(Resize {
                            pane,
                            start_x: ev.position.x,
                            start_width: this.layout.width(pane),
                        });
                    }
                    cx.notify();
                }),
            )
    }

    fn set_pane_width(&mut self, pane: Pane, width: f32, cx: &mut Context<Self>) {
        let old = self.layout.width(pane);
        self.layout.set_width(pane, width);
        if self.layout.width(pane) == old {
            return;
        }
        // Lines wrap differently now; the other buffers follow when done.
        if pane == Pane::Nick {
            self.current_buffer().remeasure();
        }
        cx.notify();
    }

    fn resize_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(r) = &self.resizing else { return };
        let dx = f32::from(x - r.start_x);
        // The user list's border is on its left: dragging right narrows it.
        let width = match r.pane {
            Pane::Userlist => r.start_width - dx,
            Pane::Sidebar | Pane::Nick => r.start_width + dx,
        };
        self.set_pane_width(r.pane, width, cx);
    }

    fn end_resize(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.resizing.take() {
            self.finish_resize(r.pane);
            cx.notify();
        }
    }

    /// Remember the new widths (saved on exit).
    fn finish_resize(&mut self, pane: Pane) {
        if pane == Pane::Nick {
            for b in self.all_buffers() {
                b.remeasure();
            }
        }
        self.window_memory.set_layout(self.layout);
    }

    fn all_buffers(&self) -> impl Iterator<Item = &Buffer> {
        std::iter::once(&self.status)
            .chain(self.test.as_ref())
            .chain(self.networks.iter().flat_map(|n| n.buffers.iter()))
    }

    /// While a pane border is dragged: follows the mouse window-wide and keeps
    /// the resize cursor wherever it is.
    fn resize_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ws = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                let w = ws.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    w.update(cx, |this, cx| {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            this.resize_to(ev.position.x, cx);
                        } else {
                            // The button was released outside the window.
                            this.end_resize(cx);
                        }
                    })
                    .ok();
                });
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                        ws.update(cx, |this, cx| this.end_resize(cx)).ok();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// The nick column's border, over the full height of the scrollback. It
    /// sits in a row laid out like a line (time, nick column), so it lines up
    /// with the gap between nicks and messages.
    fn nick_resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_row()
            .gap_2()
            .px_3()
            // Same width as the time column: the font is monospaced and times
            // are always `HH:MM`.
            .child(
                div()
                    .flex_none()
                    .text_color(gpui::transparent_black())
                    .child("00:00"),
            )
            .child(div().flex_none().w(px(self.layout.nick_width)))
            // Centred on the gap after the nick column.
            .child(
                self.resize_handle(Pane::Nick, cx)
                    .flex_none()
                    .ml(px(-(RESIZE_HANDLE + 8.) / 2.)),
            )
    }

    // ----------------------------------------------------------- scroll bar

    /// The view scrolled: show the scroll bar for a while.
    fn show_scrollbar(&mut self, cx: &mut Context<Self>) {
        self.scrollbar.linger(Instant::now());
        // Repaint when it is due to fade out (a frame late, so the fade has
        // begun and keeps itself going).
        self.scrollbar_wake = Some(cx.spawn(async move |this, cx| {
            let wait = scrollbar::LINGER + Duration::from_millis(20);
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
        cx.notify();
    }

    fn hover_scrollbar(&mut self, over: bool, cx: &mut Context<Self>) {
        if self.scrollbar.hover(over, Instant::now()) {
            if !over {
                self.show_scrollbar(cx);
            }
            cx.notify();
        }
    }

    /// The current buffer's content around the view, from the items painted
    /// this frame (lines further out count as one row each), and the height
    /// of one row. None while nothing is painted.
    fn scroll_metrics(&self) -> Option<(Metrics, Pixels)> {
        let buf = self.current_buffer();
        let view = buf.list.viewport_bounds();
        let painted = self.painted.borrow();
        let mut first: Option<(usize, Bounds<Pixels>)> = None;
        let mut last: Option<(usize, Bounds<Pixels>)> = None;
        let mut row: Option<Pixels> = None;
        for &(ix, b) in painted.iter() {
            let rows = buf.rows(ix);
            if rows == 0 || b.bottom() <= view.top() || b.top() >= view.bottom() {
                continue;
            }
            // The shortest item per row is a line that doesn't wrap.
            let height = b.size.height * (1. / rows as f32);
            row = Some(row.map_or(height, |r| r.min(height)));
            if first.is_none_or(|(f, _)| ix < f) {
                first = Some((ix, b));
            }
            if last.is_none_or(|(l, _)| ix > l) {
                last = Some((ix, b));
            }
        }
        let ((first, top), (last, bottom), row) = (first?, last?, row?);
        let (above, below) = buf.rows_outside(first, last);
        let metrics = Metrics {
            above: row * above as f32 + (view.top() - top.top()).max(px(0.)),
            view: view.size.height,
            below: row * below as f32 + (bottom.bottom() - view.bottom()).max(px(0.)),
        };
        Some((metrics, row))
    }

    /// The scroll bar, floating over the scrollback's right edge (in the
    /// lines' right padding). It comes after the list, so it sees where the
    /// list painted its items in this frame.
    fn scrollbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ws = cx.entity().downgrade();
        let paint_ws = ws.clone();
        let dragging = self.scrollbar.drag.is_some();
        canvas(
            move |bounds, window, cx| {
                let ws = ws.upgrade()?;
                let this = ws.read(cx);
                let (metrics, row) = this.scroll_metrics()?;
                let thumb = match this.scrollbar.drag {
                    Some(drag) => drag.thumb,
                    None => scrollbar::thumb(bounds.size.height, metrics)?,
                };
                // Wheel scrolling still reaches the list underneath.
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll);
                Some((hitbox, thumb, metrics, row))
            },
            move |bounds, state, window, cx| {
                let ws = paint_ws;
                if dragging {
                    // Follow the mouse window-wide until the button is let go.
                    window.set_window_cursor_style(CursorStyle::Arrow);
                    let w = ws.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        w.update(cx, |this, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                this.drag_scrollbar(ev.position.y, cx);
                            } else {
                                // Let go outside the window.
                                this.end_scrollbar_drag(cx);
                            }
                        })
                        .ok();
                    });
                    let w = ws.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                            w.update(cx, |this, cx| this.end_scrollbar_drag(cx)).ok();
                        }
                    });
                }
                let Some((hitbox, thumb, metrics, row)) = state else {
                    return;
                };
                window.set_cursor_style(CursorStyle::Arrow, &hitbox);
                let Some(this) = ws.upgrade() else { return };
                let shown = &this.read(cx).scrollbar;
                let active = shown.hovered || shown.drag.is_some();
                let opacity = shown.opacity(Instant::now());
                if opacity > 0. {
                    let width = if active {
                        scrollbar::THUMB_ACTIVE
                    } else {
                        scrollbar::THUMB
                    };
                    let thumb_bounds = Bounds::new(
                        point(
                            bounds.right() - scrollbar::INSET - width,
                            bounds.top() + thumb.top,
                        ),
                        gpui::size(width, thumb.len),
                    );
                    let alpha = if active { 0.7 } else { 0.45 };
                    window.paint_quad(
                        gpui::fill(thumb_bounds, theme::dim().opacity(alpha * opacity))
                            .corner_radii(width * 0.5),
                    );
                    if opacity < 1. {
                        window.request_animation_frame();
                    }
                }
                let w = ws.clone();
                let over = hitbox.clone();
                window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let over = over.is_hovered(window);
                        w.update(cx, |this, cx| this.hover_scrollbar(over, cx)).ok();
                    }
                });
                let w = ws.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        w.update(cx, |this, cx| this.hover_scrollbar(false, cx))
                            .ok();
                    }
                });
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || ev.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    cx.stop_propagation();
                    let y = ev.position.y;
                    ws.update(cx, |this, cx| {
                        this.start_scrollbar_drag(y, bounds, thumb, metrics, row, cx)
                    })
                    .ok();
                });
            },
        )
        .absolute()
        .top_0()
        .right_0()
        .h_full()
        .w(scrollbar::STRIP)
    }

    /// The mouse went down on the scroll bar's strip (`track`) at `y`: on the
    /// thumb it grabs it there, beside it the thumb jumps under the mouse.
    fn start_scrollbar_drag(
        &mut self,
        y: Pixels,
        track: Bounds<Pixels>,
        thumb: Thumb,
        metrics: Metrics,
        row: Pixels,
        cx: &mut Context<Self>,
    ) {
        let at = y - track.top();
        let on_thumb = thumb.contains(at);
        self.scrollbar.drag = Some(scrollbar::Drag {
            grab: if on_thumb {
                at - thumb.top
            } else {
                thumb.len * 0.5
            },
            track_top: track.top(),
            track: track.size.height,
            thumb,
            range: metrics.range(),
            row,
        });
        if !on_thumb {
            self.drag_scrollbar(y, cx);
        }
        cx.notify();
    }

    /// Scroll to where the dragged thumb is, with the mouse at `y`.
    fn drag_scrollbar(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.scrollbar.drag else {
            return;
        };
        let fraction = drag.move_to(y);
        let (range, row) = (drag.range, drag.row);
        let buf = self.current_buffer();
        let at = if fraction < 1. {
            buf.line_at_row((range * fraction) / row)
        } else {
            None
        };
        buf.list.scroll_to(match at {
            Some((ix, into)) => ListOffset {
                item_ix: ix,
                offset_in_item: row * into,
            },
            // At the bottom: follow new lines again.
            None => ListOffset {
                item_ix: usize::MAX,
                offset_in_item: px(0.),
            },
        });
        cx.notify();
    }

    fn end_scrollbar_drag(&mut self, cx: &mut Context<Self>) {
        if self.scrollbar.drag.take().is_some() {
            self.show_scrollbar(cx);
        }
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

    fn push(&mut self, ni: usize, bi: usize, line: Line, level: Activity) {
        let line = self.enrich(Some(ni), bi, line);
        let visible = self.current() == Some((ni, bi));
        let seen = self.is_seen(Some((ni, bi)));
        let max = self.config.settings.display.scrollback();
        let buf = &mut self.networks[ni].buffers[bi];
        buf.set_max_lines(max);
        buf.push(line, level, visible, seen);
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

    // ------------------------------------------------------------- typing

    /// The input changed: tell the buffer we're typing (or not any more).
    fn on_input_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        let command = text.starts_with('/') && !text.starts_with("//");
        let place = if self.config.settings.input.send_typing && !command {
            self.current().and_then(|(ni, bi)| {
                let b = &self.networks[ni].buffers[bi];
                matches!(b.kind, BufferKind::Channel | BufferKind::Query)
                    .then(|| (self.networks[ni].id, b.target.clone()))
            })
        } else {
            None
        };
        let out = self
            .typing
            .edit(place, !text.trim().is_empty(), Instant::now());
        self.send_typing(out, cx);
        self.schedule_typing(cx);
    }

    fn send_typing(&mut self, out: Vec<(crate::typing::Place, Typing)>, cx: &mut Context<Self>) {
        for ((net_id, target), state) in out {
            if let Some(ni) = self.networks.iter().position(|n| n.id == net_id) {
                self.send(ni, ClientCommand::Typing { target, state }, cx);
            }
        }
    }

    /// Hand typing notifications to their connections now and send them with
    /// the next render, for callers without a context.
    fn queue_typing(&mut self, out: Vec<(crate::typing::Place, Typing)>) {
        for ((net_id, target), state) in out {
            if let Some(net) = self.networks.iter_mut().find(|n| n.id == net_id) {
                net.conn.command(ClientCommand::Typing { target, state });
                self.typing_flush = true;
            }
        }
    }

    /// Wake for `paused` when typing stops.
    fn schedule_typing(&mut self, cx: &mut Context<Self>) {
        self.typing_timer = self.typing.deadline().map(|due| {
            cx.spawn(async move |this, cx| {
                let wait = due.saturating_duration_since(Instant::now());
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |ws, cx| {
                    let out = ws.typing.tick(Instant::now());
                    ws.send_typing(out, cx);
                    ws.schedule_typing(cx);
                });
            })
        });
    }

    /// The strip below the header, for any buffer of a network, always there
    /// (so nothing moves when someone starts typing): "bob is typing…" on
    /// the left (channels and queries), our user modes and host on the right
    /// while connected. Clicking those opens the mode toggles.
    fn render_status_strip(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (ni, bi) = self.current()?;
        let net = &self.networks[ni];
        let b = &net.buffers[bi];
        let typing = (self.config.settings.display.show_typing
            && matches!(b.kind, BufferKind::Channel | BufferKind::Query))
        .then(|| net.typists(&b.target, Instant::now()))
        .filter(|t| !t.is_empty())
        .map(|typists| {
            let names: Vec<&str> = typists.iter().map(|t| t.nick.as_str()).collect();
            let verb = if names.len() == 1 { "is" } else { "are" };
            format!("{} {verb} typing…", name_list(&names))
        });
        let own = net.is_online().then(|| own_status(net)).flatten();
        Some(
            div()
                .flex()
                .flex_none()
                .flex_row()
                .items_center()
                .h(px(STRIP_HEIGHT))
                .px_3()
                .gap_3()
                .text_size(px(12.))
                .text_color(theme::dim())
                .border_b_1()
                .border_color(theme::border())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .children(typing),
                )
                .children(own.map(|text| {
                    div()
                        .id("own-status")
                        .flex_none()
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme::text()))
                        .child(text)
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::status_menu))
                        .on_mouse_down(MouseButton::Right, cx.listener(Self::status_menu))
                })),
        )
    }

    /// The menu of the strip's modes and host: the mode toggles, copying the
    /// host.
    fn status_menu(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ni) = self.current_net() else {
            return;
        };
        let net = &self.networks[ni];
        let host = net
            .conn
            .state()
            .me()
            .and_then(|u| u.host.as_deref())
            .map(|h| net.decode(h));
        let mut items = self.mode_items(ni);
        if let Some(host) = host {
            items.push(MenuItem::separator());
            items.push(MenuItem::action("Copy host", CopyText { text: host }));
        }
        cx.stop_propagation();
        self.open_menu(items, ev.position, window, cx);
    }

    /// Checkable toggles for our user modes on network `ni`: `+x` (only
    /// where the server has it) and `+i`. They act on the current network,
    /// which is the one shown.
    fn mode_items(&self, ni: usize) -> Vec<MenuItem> {
        let net = &self.networks[ni];
        let online = net.is_online();
        let st = net.conn.state();
        let nick = net.decode(&st.nick);
        let toggle = |label: &str, mode: u8| {
            let on = st.user_modes.contains(&mode);
            let sign = if on { '-' } else { '+' };
            let command = format!("/mode {nick} {sign}{}", mode as char);
            MenuItem::action(label.to_string(), RunCommand { command })
                .checked(on)
                .disabled(!online)
        };
        let mut items = Vec::new();
        if st.server_user_modes.contains(&b'x') {
            items.push(toggle("Hide my host (+x)", b'x'));
        }
        items.push(toggle("Invisible (+i)", b'i'));
        items
    }

    fn render_paste_prompt(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let lines = self.paste.as_ref()?;
        let target = self
            .current_target()
            .map(|(ni, t)| self.networks[ni].decode(&t))
            .unwrap_or_default();
        Some(
            ui::banner(
                ui::Edge::Top,
                ui::Tone::Warning,
                format!("Paste {} lines to {target}?", lines.len()),
            )
            .child(
                ui::button(
                    "paste-send",
                    format!("Send {} messages (Enter)", lines.len()),
                )
                .primary()
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.send_paste(cx);
                    this.focus_input(window, cx);
                })),
            )
            .child(ui::button("paste-join", "Join into one line").on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| this.join_paste(window, cx)),
            ))
            .child(
                ui::button("paste-cancel", "Cancel (Esc)").on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        this.paste = None;
                        this.focus_input(window, cx);
                        cx.notify();
                    },
                )),
            ),
        )
    }

    // ----------------------------------------------------------- connection

    /// Connect a configured network by name. Returns `false` if there is none.
    fn connect_named(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        if self.waits_for_unlock(name, cx) {
            // Asked by hand: ask for the master password now.
            self.passwords
                .update(cx, |p, cx| p.request_unlock(None, cx));
            return true;
        }
        match self.spec_for(name, cx) {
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
        let mode = self.joinpart_for(ni, 0);
        self.networks[ni].buffers[0].set_joinpart(mode);
        self.restore_session(ni);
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
        let mut net_cfg = net.spec.net_config(&server);
        // A stored policy, or this session's upgrade, means TLS and nothing else.
        let sts_port = self
            .sts
            .get(&server.host, unix_now())
            .map(|p| p.port)
            .or_else(|| net.session_sts_port(&server.host));
        if let Some(port) = sts_port {
            network::enforce_sts(&mut net_cfg, port);
        }
        net.host = server.host.clone();
        net.port = net_cfg.port;
        net.tls = net_cfg.tls;
        net.upgrading = false;
        net.sts_seen = false;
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
            TlsMode::Verified if sts_port.is_some() => "TLS, required by the server's STS policy",
            TlsMode::Verified => "TLS",
            TlsMode::Insecure => "TLS, certificate NOT verified",
        };
        let text = format!("Connecting to {}:{} ({note})", net_cfg.host, net_cfg.port);
        let attempts = self.networks[ni].attempts;
        self.conn_note(
            ni,
            &match attempts {
                0 => text.clone(),
                n => format!("{text}, reconnect attempt {n}"),
            },
        );
        self.push(ni, 0, Line::event(format!("{text}…")), Activity::None);

        let (out_tx, out_rx) = async_channel::unbounded::<Vec<u8>>();
        let (in_tx, in_rx) = async_channel::unbounded::<TransportEvent>();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move { sanirc_net::connect(&net_cfg).await })
                .await;
            match result {
                Ok(transport) => {
                    let peer = transport.peer();
                    bg.spawn(sanirc_net::pump(transport, in_tx, out_rx))
                        .detach();
                    let update = this.update(cx, |ws, cx| {
                        ws.on_connected(id, generation, out_tx, peer, cx)
                    });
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
        peer: Option<std::net::SocketAddr>,
        cx: &mut Context<Self>,
    ) {
        // A stale attempt drops `out` here, which closes its transport.
        let Some(ni) = self.live(id, generation) else {
            return;
        };
        match peer {
            Some(addr) => self.conn_note(ni, &format!("Connected to {addr}")),
            None => self.conn_note(ni, "Connected"),
        }
        let net = &mut self.networks[ni];
        net.connecting = false;
        net.out = Some(out);
        net.conn
            .handle_connected(Instant::now(), net.tls.security());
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
        self.conn_note(ni, &format!("Connection failed: {err}"));
        let line = Line::error(format!("Connection failed: {err}"));
        self.push(ni, 0, line, Activity::Highlight);
        self.networks[ni].next_server();
        self.schedule_reconnect(ni, cx);
        cx.notify();
    }

    /// Try again later, with exponential backoff, if the network wants that.
    fn schedule_reconnect(&mut self, ni: usize, cx: &mut Context<Self>) {
        if !self.networks[ni].spec.reconnect {
            self.conn_note(ni, "Not reconnecting: turned off for this network");
            return;
        }
        let net = &mut self.networks[ni];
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
            "Reconnecting in {} s (attempt {})",
            delay.as_secs(),
            self.networks[ni].attempts
        );
        self.conn_note(ni, &text);
        let text = format!("{text}. /disconnect cancels.");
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
            let registered = matches!(ev, Event::Registered { .. });
            self.apply_event(ni, ev, cx);
            if registered {
                self.run_connect_commands(ni, cx);
            }
        }
        self.schedule_timer(ni, cx);
        cx.notify();
    }

    /// Once registered: the network's connect commands, in order, as if typed
    /// in its server buffer (`$nick` is the current nick; a line without `/`
    /// is sent as it is), then the auto-join the connection held for them.
    fn run_connect_commands(&mut self, ni: usize, cx: &mut Context<Self>) {
        let commands: Vec<String> = self.networks[ni]
            .spec
            .connect_commands
            .iter()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .collect();
        if !commands.is_empty() {
            let n = commands.len();
            let plural = if n == 1 { "" } else { "s" };
            self.conn_note(ni, &format!("Running {n} connect command{plural}"));
            let nick = self.networks[ni].decode(&self.networks[ni].conn.state().nick);
            let outer = self.exec_net.replace(ni);
            for command in commands {
                let line = command.replace("$nick", &nick);
                if line.starts_with('/') {
                    self.execute(&line, cx);
                } else {
                    self.send(ni, ClientCommand::Raw(line.into_bytes()), cx);
                }
            }
            self.exec_net = outer;
        }
        self.send(ni, ClientCommand::Autojoin, cx);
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

    /// Route a connection event (see `router`) and carry out what it asks for.
    fn apply_event(&mut self, ni: usize, ev: Event, cx: &mut Context<Self>) {
        let current = self.current().and_then(|(n, b)| (n == ni).then_some(b));
        self.log_raw(ni, &ev);
        let net = &mut self.networks[ni];
        net.replies.prune(Instant::now());
        let display = &self.config.settings.display;
        for action in router::route(net, &self.templates, display, current, ev) {
            match action {
                Action::Push {
                    buffer,
                    line,
                    level,
                } => self.push(ni, buffer, line, level),
                Action::Select(bi) => {
                    let sel = self.selection_for(ni, bi);
                    self.set_selection(sel);
                }
                Action::Renamed { old, new } => {
                    let net_id = self.networks[ni].id;
                    if let Selection::Buffer { net, target } = &mut self.selected
                        && *net == net_id
                        && *target == old
                    {
                        *target = new;
                    }
                }
                Action::Reconnect => self.schedule_reconnect(ni, cx),
                Action::ConnectNow => self.start_connection(ni, cx),
                Action::StsPolicy {
                    host,
                    port,
                    duration,
                } => {
                    if self.sts.set(&host, port, duration, unix_now()) {
                        self.save_sts();
                    }
                }
                Action::StsReschedule { host } => {
                    if self.sts.reschedule(&host, unix_now()) {
                        self.save_sts();
                    }
                }
                Action::Opened(bi) => self.opened(ni, bi),
                Action::Settle {
                    echo,
                    delivery,
                    time,
                } => {
                    for buf in &mut self.networks[ni].buffers {
                        if buf.settle(echo, delivery, time) {
                            break;
                        }
                    }
                }
                Action::Record {
                    target,
                    query,
                    raw,
                    time,
                    highlight,
                } => self.record(ni, &target, query, &raw, time, highlight),
            }
        }
    }

    // ------------------------------------------------- logs and history

    fn log_config(&self) -> Option<LogConfig> {
        const MB: u64 = 1024 * 1024;
        let paths = self.paths.as_ref()?;
        let l = &self.config.settings.log;
        // 0 days: keep forever.
        let keep = |days: u32| (days > 0).then_some(days);
        Some(LogConfig {
            logs_dir: paths.logs_dir(),
            raw: Rotation {
                max_size: u64::from(RAW_MAX_SIZE.clamp(l.raw_max_size)) * MB,
                daily: true,
                keep_days: keep(RAW_KEEP_DAYS.clamp(l.raw_keep_days)),
            },
            chat: Rotation {
                max_size: u64::from(CHAT_MAX_SIZE.clamp(l.chat_max_size)) * MB,
                daily: false,
                keep_days: keep(CHAT_KEEP_DAYS.clamp(l.chat_keep_days)),
            },
        })
    }

    /// Protocol lines to the raw log, if it's on; the end of a connection
    /// there and in the app log too.
    fn log_raw(&self, ni: usize, ev: &Event) {
        let (outgoing, line) = match ev {
            Event::RawIn(line) => (false, line),
            Event::RawOut(line) => (true, line),
            Event::Disconnected {
                reason,
                requested,
                banned,
                ..
            } => {
                let by = if *requested { " (requested)" } else { "" };
                self.conn_note(ni, &format!("Disconnected{by}: {reason}"));
                if let Some(why) = banned {
                    self.conn_note(ni, &format!("Not reconnecting: banned ({why})"));
                }
                return;
            }
            Event::Registered { nick } => {
                // The raw log has the 001 already.
                let network = log_name(&self.networks[ni]);
                log::info!("{network}: registered as {}", String::from_utf8_lossy(nick));
                return;
            }
            _ => return,
        };
        let Some(logger) = self
            .logger
            .as_ref()
            .filter(|_| self.config.settings.log.raw && self.networks[ni].spec.log)
        else {
            return;
        };
        logger.record(Record::Raw {
            network: log_name(&self.networks[ni]),
            time: jiff::Timestamp::now(),
            outgoing,
            // The connection hid the passwords already (see `Redactor`).
            line: line.clone(),
        });
    }

    /// A step of connecting (attempt, outcome, reconnect) to the app log and,
    /// marked `*`, to the raw log: a failed attempt has no protocol lines, so
    /// without this neither log would show it.
    fn conn_note(&self, ni: usize, text: &str) {
        let net = &self.networks[ni];
        let network = log_name(net);
        log::info!("{network}: {text}");
        if let Some(logger) = &self.logger
            && self.config.settings.log.raw
            && net.spec.log
        {
            logger.record(Record::RawNote {
                network,
                time: jiff::Timestamp::now(),
                text: text.to_string(),
            });
        }
    }

    /// A conversation line to the chat log of `target` and to its history.
    fn record(
        &self,
        ni: usize,
        target: &[u8],
        query: bool,
        raw: &[u8],
        time: jiff::Timestamp,
        highlight: bool,
    ) {
        let log = &self.config.settings.log;
        let Some(logger) = &self.logger else { return };
        let net = &self.networks[ni];
        if !log.enabled || (query && !log.queries) || !net.spec.log {
            return;
        }
        let st = net.conn.state();
        let key = st.casemapping().fold(target);
        // Received lines are redacted already; ours built from a local echo
        // aren't. The connection knows every password seen so far.
        let raw = net.conn.redact(raw);
        let network = log_name(net);
        let msg = sanirc_client::proto::Message::parse(&raw).ok();
        let tz = jiff::tz::TimeZone::system();
        let chat = msg.as_ref().and_then(|m| {
            let ev = replay::text_event(m, &st.nick, net)?;
            match &ev {
                // A query's nick change is in both nicks' logs; this is the new one's.
                TextEvent::NickChange { old, new } | TextEvent::YourNickChange { old, new }
                    if query && st.casemapping().eq(m.param(0).unwrap_or_default(), target) =>
                {
                    Some(renamed_from_line(time, old, new, &tz))
                }
                _ => chat_line(time, &ev, &tz),
            }
        });
        if let Some(line) = chat {
            logger.record(Record::Chat {
                network: network.clone(),
                target: key.clone(),
                line,
            });
        }
        let msgid = msg.and_then(|m| m.tags.get("msgid").map(str::to_string));
        logger.record(Record::History {
            network,
            target: key,
            row: HistoryRow {
                time_ms: time.as_millisecond(),
                own_nick: st.nick.clone(),
                highlight,
                raw,
                msgid,
            },
        });
    }

    /// Fill a just-opened channel or query buffer with its history, ending
    /// with a separator before the live lines.
    /// A buffer was created: set how it shows joins and parts, then fill it
    /// with its history.
    fn opened(&mut self, ni: usize, bi: usize) {
        let mode = self.joinpart_for(ni, bi);
        self.networks[ni].buffers[bi].set_joinpart(mode);
        self.replay(ni, bi);
    }

    /// How buffer `bi` shows join, part, quit and nick change lines: the
    /// channel's option (`channels.toml`), else the network's
    /// (`networks.toml`), else the global setting.
    fn joinpart_for(&self, ni: usize, bi: usize) -> JoinPartMode {
        let net = &self.networks[ni];
        let b = &net.buffers[bi];
        let global = self.config.settings.display.joinpart;
        let Some(name) = net.spec.name.as_deref() else {
            return global;
        };
        let channel = match b.kind {
            BufferKind::Channel => self.channel_joinpart(ni, bi),
            _ => None,
        };
        channel
            .or_else(|| self.config.networks.find(name).and_then(|e| e.joinpart))
            .unwrap_or(global)
    }

    /// The channel's option, if `channels.toml` has one, for channel buffer
    /// `bi` of a network from `networks.toml`.
    fn channel_joinpart(&self, ni: usize, bi: usize) -> Option<JoinPartMode> {
        let net = &self.networks[ni];
        let b = &net.buffers[bi];
        let name = net.spec.name.as_deref()?;
        let cm = net.conn.state().casemapping();
        let key = cm.fold(&b.target);
        self.config
            .channels
            .find(name, |c| cm.fold(c.as_bytes()) == key)?
            .joinpart
    }

    /// The submenu that sets the channel's option, for channel buffer `bi`
    /// of a network from `networks.toml` (others have no channel options).
    fn joinpart_menu(&self, ni: usize, bi: usize) -> Option<MenuItem> {
        let net = &self.networks[ni];
        let name = net.spec.name.as_deref()?;
        if net.buffers[bi].kind != BufferKind::Channel || self.paths.is_none() {
            return None;
        }
        let current = self.channel_joinpart(ni, bi);
        let network = self
            .config
            .networks
            .find(name)
            .and_then(|e| e.joinpart)
            .unwrap_or(self.config.settings.display.joinpart);
        let state = match network {
            JoinPartMode::Show => "shown",
            JoinPartMode::Collapse => "collapsed",
            JoinPartMode::Hide => "hidden",
        };
        let mut items = vec![
            MenuItem::action(
                format!("As set for the network ({state})"),
                SetJoinPart { mode: None },
            )
            .checked(current.is_none()),
            MenuItem::separator(),
        ];
        for mode in JoinPartMode::ALL {
            let label = match mode {
                JoinPartMode::Show => "Show every line",
                JoinPartMode::Collapse => "Collapse runs into one line",
                JoinPartMode::Hide => "Hide them",
            };
            let action = SetJoinPart {
                mode: Some(mode.name().into()),
            };
            items.push(MenuItem::action(label, action).checked(current == Some(mode)));
        }
        Some(MenuItem::submenu("Join, part and quit messages", items))
    }

    /// Store how the current channel shows joins and parts (`None`: as set
    /// for its network) in `channels.toml`, and show them so.
    fn set_channel_joinpart(&mut self, mode: Option<JoinPartMode>) {
        let Some((ni, bi)) = self.current() else {
            return;
        };
        let net = &self.networks[ni];
        let b = &net.buffers[bi];
        let (Some(paths), Some(network)) = (self.paths.clone(), net.spec.name.clone()) else {
            return;
        };
        if b.kind != BufferKind::Channel {
            return;
        }
        let channel = net.decode(&b.target);
        let cm = net.conn.state().casemapping();
        let key = cm.fold(&b.target);
        let is_channel = |c: &str| cm.fold(c.as_bytes()) == key;
        match edit_channels(&paths, |doc| {
            doc.set_channel_joinpart(&network, &channel, is_channel, mode)
        }) {
            Ok(file) => {
                self.config.channels = file;
                let mode = self.joinpart_for(ni, bi);
                self.networks[ni].buffers[bi].set_joinpart(mode);
            }
            Err(e) => self.push(
                ni,
                bi,
                Line::error(format!("Cannot store the channel's option: {e}")),
                Activity::None,
            ),
        }
    }

    /// Settings changed: every buffer shows joins and parts as now set.
    fn refresh_joinpart(&mut self) {
        for ni in 0..self.networks.len() {
            for bi in 0..self.networks[ni].buffers.len() {
                let mode = self.joinpart_for(ni, bi);
                self.networks[ni].buffers[bi].set_joinpart(mode);
            }
        }
    }

    fn replay(&mut self, ni: usize, bi: usize) {
        let limit = self.config.settings.display.replay();
        let Some(logger) = &self.logger else { return };
        let net = &self.networks[ni];
        let b = &net.buffers[bi];
        if !matches!(b.kind, BufferKind::Channel | BufferKind::Query) || !b.lines.is_empty() {
            return;
        }
        let key = net.conn.state().casemapping().fold(&b.target);
        let rows = logger.recent(&log_name(net), &key, limit);
        let lines: Vec<Line> = rows
            .iter()
            .filter_map(|r| replay::line(&self.templates, net, r))
            .collect();
        if lines.is_empty() {
            return;
        }
        let count = lines.len();
        let max = self.config.settings.display.scrollback();
        self.networks[ni].buffers[bi].set_max_lines(max);
        for line in lines {
            let line = self.enrich(Some(ni), bi, line);
            self.networks[ni].buffers[bi].push(line, Activity::None, true, true);
        }
        let end = Line::event(format!(
            "End of history ({count} line{}).",
            if count == 1 { "" } else { "s" }
        ))
        .colored(theme::dim());
        self.networks[ni].buffers[bi].push(end, Activity::None, true, true);
    }

    /// The buffer of `target`, created (and filled with its history) if needed.
    fn open_buffer(&mut self, ni: usize, kind: BufferKind, target: &[u8]) -> usize {
        let before = self.networks[ni].buffers.len();
        let bi = self.networks[ni].buffer_for(kind, target);
        if self.networks[ni].buffers.len() > before {
            self.opened(ni, bi);
        }
        bi
    }

    /// A network was renamed in the settings: the open network takes the new
    /// name (so it keeps getting its settings), and its log folder, history
    /// and saved session follow.
    fn network_renamed(&mut self, old: &str, new: &str) {
        // The configuration still has the old entry (it is reloaded after this).
        let entry = self.config.networks.find(old).cloned();
        // Where the files are now; they follow the new name if they can,
        // else that place is remembered as `log_folder`.
        let current = entry
            .as_ref()
            .and_then(|e| e.log_folder.clone())
            .unwrap_or_else(|| old.to_string());
        let moved = self
            .logger
            .as_ref()
            .is_none_or(|l| l.rename_network(&current, new));
        let log_folder = (!moved).then_some(current);
        for net in &mut self.networks {
            if net
                .spec
                .name
                .as_ref()
                .is_some_and(|n| n.eq_ignore_ascii_case(old))
            {
                net.spec.name = Some(new.to_string());
                net.spec.log_folder.clone_from(&log_folder);
            }
        }
        // The channels' options follow the network.
        if let Some(paths) = &self.paths
            && paths.channels().exists()
        {
            match edit_channels(paths, |doc| doc.rename_channels_network(old, new)) {
                Ok(file) => self.config.channels = file,
                Err(e) => {
                    log::warn!("cannot rename {old} in channels.toml: {e}");
                    self.status_line(Line::error(format!(
                        "Cannot move the channel options of {old} to {new}: {e}"
                    )));
                }
            }
        }
        if let (Some(paths), Some(entry)) = (&self.paths, entry)
            && entry.log_folder != log_folder
        {
            // The file has the new name already; only `log_folder` changes.
            let before = NetworkEntry {
                name: new.to_string(),
                ..entry
            };
            let after = NetworkEntry {
                log_folder: log_folder.clone(),
                ..before.clone()
            };
            if let Err(e) = edit_networks(paths, &self.default_nick, |doc| {
                doc.upsert_network(Some(&before), &after)
            }) {
                log::warn!("cannot store the log folder of {new}: {e}");
                self.status_line(Line::error(format!(
                    "Cannot store where the logs of {new} are: {e}"
                )));
            }
        }
        if let Some(folder) = &log_folder {
            self.status_line(Line::event(format!(
                "The logs of {new} stay in \"{folder}\": a folder named \"{new}\" exists already."
            )));
        }
        let saved = self
            .session
            .network
            .keys()
            .find(|n| n.eq_ignore_ascii_case(old))
            .cloned();
        if let Some(entry) = saved.and_then(|k| self.session.network.remove(&k)) {
            self.session.network.insert(new.to_string(), entry);
        }
    }

    /// Reopen the channels and queries a named network had open at the last
    /// exit, if the network (or else the global setting) says so; the
    /// channels are joined when it connects.
    fn restore_session(&mut self, ni: usize) {
        let spec = &self.networks[ni].spec;
        let wanted = spec
            .restore_session
            .unwrap_or(self.config.settings.buffers.restore_session);
        let Some(name) = spec.name.clone().filter(|_| wanted) else {
            return;
        };
        let Some(saved) = self
            .session
            .network
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(&name))
            .map(|(_, s)| s.clone())
        else {
            return;
        };
        for channel in &saved.channels {
            self.open_buffer(ni, BufferKind::Channel, channel.as_bytes());
            let net = &mut self.networks[ni];
            let cm = net.conn.state().casemapping();
            if !net.rejoin.iter().any(|(c, _)| cm.eq(c, channel.as_bytes())) {
                net.rejoin.push((channel.as_bytes().to_vec(), None));
            }
        }
        for nick in &saved.queries {
            self.open_buffer(ni, BufferKind::Query, nick.as_bytes());
        }
    }

    /// Write `state/session.toml`: the open networks' channels and queries
    /// replace their entries; networks not open this time keep theirs.
    fn save_session(&mut self) {
        let Some(paths) = &self.paths else { return };
        for net in &self.networks {
            let Some(name) = &net.spec.name else { continue };
            let cm = net.conn.state().casemapping();
            let rejoin = |t: &[u8]| net.rejoin.iter().any(|(c, _)| cm.eq(c, t));
            let channels = net
                .buffers
                .iter()
                .filter(|b| b.kind == BufferKind::Channel && (b.joined || rejoin(&b.target)))
                .map(|b| net.decode(&b.target))
                .collect();
            let queries = net
                .buffers
                .iter()
                .filter(|b| b.kind == BufferKind::Query)
                .map(|b| net.decode(&b.target))
                .collect();
            self.session
                .network
                .retain(|n, _| !n.eq_ignore_ascii_case(name));
            self.session
                .network
                .insert(name.clone(), NetworkSession { channels, queries });
        }
        if let Err(e) = self.session.save(&paths.session()) {
            log::warn!("cannot save {}: {e}", paths.session().display());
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
        let done = self.typing.finish();
        self.send_typing(done, cx);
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
            // Needs the window, which actions get: dispatch one, deferred
            // because the window is busy running this command.
            "settings" => {
                let action: Box<dyn gpui::Action> = if args.is_empty() {
                    Box::new(OpenSettings)
                } else {
                    Box::new(EditNetwork {
                        name: args.to_string(),
                    })
                };
                cx.defer(move |cx| cx.dispatch_action(action.as_ref()));
            }
            "reload" => self.reload_config(cx),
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
                let bi = self.open_buffer(ni, BufferKind::Query, arg1.as_bytes());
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
            "ban" | "unban" | "kick" | "kickban" => {
                let command = name.to_ascii_lowercase();
                self.ban_command(&command, arg1, tail, cx);
            }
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
            // `/ctcp` sends a request, `/nctcp` a reply.
            "ctcp" | "nctcp" => {
                let Some(ni) = self.require_net() else { return };
                let reply = name.eq_ignore_ascii_case("nctcp");
                let (cmd, cargs) = tail.split_once(' ').unwrap_or((tail, ""));
                if arg1.is_empty() || cmd.is_empty() {
                    let usage = if reply { "nctcp" } else { "ctcp" };
                    return self.push_current(Line::error(format!(
                        "Usage: /{usage} <target> <command> [args]"
                    )));
                }
                self.send_ctcp(ni, arg1, cmd, cargs.trim(), reply, cx);
            }
            "ping" => {
                let Some(ni) = self.require_net() else { return };
                if arg1.is_empty() {
                    return self.push_current(Line::error("Usage: /ping <nick|#channel>"));
                }
                self.send_ctcp(ni, arg1, "PING", "", false, cx);
            }
            "quote" | "raw" => {
                let Some(ni) = self.require_net() else { return };
                self.send_typed(ni, args, cx);
            }
            // `/notify`: the list; `/notify [-n net1,net2] <nick>`: toggle.
            "notify" => {
                let mut words = args.split_whitespace();
                let (networks, nick) = match words.next() {
                    Some("-n") => {
                        let nets: Vec<String> = words
                            .next()
                            .unwrap_or_default()
                            .split(',')
                            .filter(|n| !n.is_empty())
                            .map(String::from)
                            .collect();
                        (nets, words.next())
                    }
                    first => (Vec::new(), first),
                };
                match nick {
                    None => self.show_notify_list(),
                    Some(nick) => {
                        let add = self.config.notify.find(nick).is_none();
                        if self.notify_edit(nick, &networks, add, cx) {
                            let text = if add {
                                format!("Added {nick} to the notify list.")
                            } else {
                                format!("Removed {nick} from the notify list.")
                            };
                            self.push_current(Line::event(text));
                        }
                    }
                }
            }
            "setname" => {
                let Some(ni) = self.require_net() else { return };
                if args.is_empty() {
                    return self.push_current(Line::error("Usage: /setname <real name>"));
                }
                if self.networks[ni].conn.state().has_cap("setname") {
                    self.send_typed(ni, &format!("SETNAME :{args}"), cx);
                } else {
                    self.push_current(Line::error(
                        "This server can't change the real name while connected (no setname).",
                    ));
                }
            }
            // Without arguments: the operator login saved for the network.
            "oper" => {
                let Some(ni) = self.require_net() else { return };
                if !args.is_empty() {
                    self.send_typed(ni, rest, cx);
                } else if self.networks[ni].spec.client.oper.is_some() {
                    self.send(ni, ClientCommand::Oper, cx);
                } else {
                    self.push_current(Line::error(
                        "No operator login saved for this network (Settings → Networks → Login), or use /oper <name> <password>.",
                    ));
                }
            }
            "quit" => {
                let Some(ni) = self.require_net() else { return };
                self.send(ni, ClientCommand::Quit(opt(args)), cx);
            }
            "close" => self.close_current(cx),
            "clear" => self.current_buffer_mut().clear(),
            "help" => self.show_help(),
            "caps" => self.show_caps(),
            "testbuffer" => self.show_test_buffer(),
            _ => {
                let Some(ni) = self.require_net() else { return };
                self.send_typed(ni, rest, cx);
            }
        }
    }

    /// `/ban <nick|mask> [type]`, `/unban <mask|nick>`, `/kick <nick>
    /// [reason]` and `/kickban <nick> [reason]`, in the current channel. A
    /// nick's mask is built by `input.ban_type` (or the type given to /ban);
    /// with its host unknown, `nick!*@*`.
    fn ban_command(&mut self, name: &str, arg: &str, rest: &str, cx: &mut Context<Self>) {
        let usage = match name {
            "ban" => "/ban <nick|mask> [host|domain|user-host|user-domain|nick]",
            "unban" => "/unban <mask|nick>",
            "kick" => "/kick <nick> [reason]",
            _ => "/kickban <nick> [reason]",
        };
        let channel = self
            .current()
            .filter(|&(ni, bi)| self.networks[ni].buffers[bi].kind == BufferKind::Channel);
        let Some((ni, bi)) = channel else {
            return self.push_current(Line::error(format!("/{name} works in a channel")));
        };
        if arg.is_empty() {
            return self.push_current(Line::error(format!("Usage: {usage}")));
        }
        let chan = self.networks[ni].decode(&self.networks[ni].buffers[bi].target);
        let is_mask = arg.contains(['!', '@', '*']);
        let mut ty = self.config.settings.input.ban_type;
        if name == "ban" && !rest.is_empty() {
            match BanType::from_name(rest) {
                Some(t) => ty = t,
                None => return self.push_current(Line::error(format!("Usage: {usage}"))),
            }
        }
        let mut lines = Vec::new();
        if name != "kick" {
            let mask = if is_mask && name != "kickban" {
                arg.to_string()
            } else {
                match self.mask_for(ni, arg, ty) {
                    Ok(mask) => mask,
                    Err(e) => return self.push_current(Line::error(e)),
                }
            };
            let sign = if name == "unban" { '-' } else { '+' };
            lines.push(format!("MODE {chan} {sign}b {mask}"));
        }
        if name == "kick" || name == "kickban" {
            let reason = if rest.is_empty() { arg } else { rest };
            lines.push(format!("KICK {chan} {arg} :{reason}"));
        }
        for line in lines {
            self.send(ni, ClientCommand::Raw(line.into_bytes()), cx);
        }
    }

    /// The ban mask of `ty` for `nick` on network `ni`; with its host unknown
    /// `nick!*@*`, said in a note. An error for a nick nobody knows.
    fn mask_for(&mut self, ni: usize, nick: &str, ty: BanType) -> Result<String, String> {
        let net = &self.networks[ni];
        let Some(u) = net.conn.state().user(nick.as_bytes()) else {
            return Err(format!(
                "{nick} isn't in any channel with you; ban a mask instead"
            ));
        };
        let user = u.user.as_deref().map(|b| net.decode(b));
        let host = u.host.as_deref().map(|b| net.decode(b));
        let nick = net.decode(&u.nick);
        if host.is_none() {
            self.push_current(Line::event(format!(
                "{nick}'s host isn't known: banning {nick}!*@*"
            )));
        }
        Ok(banmask::ban_mask(
            &nick,
            user.as_deref(),
            host.as_deref(),
            ty,
        ))
    }

    /// Send a CTCP request (with `reply`: a reply, as a NOTICE). A PING
    /// without an argument gets a timestamp; its replies show the round trip.
    fn send_ctcp(
        &mut self,
        ni: usize,
        target: &str,
        command: &str,
        args: &str,
        reply: bool,
        cx: &mut Context<Self>,
    ) {
        let command = command.to_ascii_uppercase();
        let mut args = args.to_string();
        if command == "PING" && !reply {
            if args.is_empty() {
                args = jiff::Timestamp::now().as_millisecond().to_string();
            }
            self.networks[ni].ping_sent(args.clone(), Instant::now());
        }
        let body = if args.is_empty() {
            command.clone()
        } else {
            format!("{command} {args}")
        };
        let verb = if reply { "NOTICE" } else { "PRIVMSG" };
        let line = format!("{verb} {target} :\x01{body}\x01");
        self.send(ni, ClientCommand::Raw(line.into_bytes()), cx);
        // A request's echo (echo-message) shows it, see the router; a reply's
        // echo isn't shown, so it is shown here.
        if reply || !self.networks[ni].conn.state().has_cap("echo-message") {
            let event = TextEvent::CtcpSent {
                target: target.to_string(),
                command,
                args,
            };
            self.push_current(Line::from_event(&self.templates, event));
        }
    }

    /// Send a raw line the user typed; its replies will go to the current
    /// buffer (see `replies`).
    fn send_typed(&mut self, ni: usize, line: &str, cx: &mut Context<Self>) {
        let origin = self
            .current()
            .filter(|&(n, _)| n == ni)
            .map(|(_, bi)| self.networks[ni].buffers[bi].target.clone());
        let net = &mut self.networks[ni];
        let line = line.as_bytes().to_vec();
        // With labels, the replies say where they belong; otherwise they're
        // matched to the command by kind.
        if net.conn.state().has_cap("labeled-response") {
            let id = net.next_request;
            net.next_request += 1;
            net.requests.insert(id, origin);
            self.send(ni, ClientCommand::Request { line, id }, cx);
        } else {
            net.replies
                .sent(&String::from_utf8_lossy(&line), origin, Instant::now());
            self.send(ni, ClientCommand::Raw(line), cx);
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
            self.conn_note(ni, "Connection attempt cancelled");
            self.push_current(Line::event("Connection attempt cancelled."));
        } else if had_reconnect {
            self.conn_note(ni, "Reconnect cancelled");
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

    fn reload_config(&mut self, cx: &mut Context<Self>) {
        self.load_config(cx);
        // `[secrets] store` edited by hand: open that store (no moving).
        let store = self.config.settings.secrets.store;
        if store != self.passwords.read(cx).setting() {
            let paths = self.paths.clone();
            self.passwords
                .update(cx, |p, cx| p.configure(paths, store, cx));
            let names = self.network_names();
            self.passwords.update(cx, |p, cx| p.start(names, cx));
        }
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

    /// `/caps`: the capabilities enabled on this connection (with the values
    /// the server gave them), and what else the server offers.
    fn show_caps(&mut self) {
        let Some(ni) = self.require_net() else { return };
        let net = &self.networks[ni];
        if !net.is_online() {
            return self.push_current(Line::event("Not connected."));
        }
        let state = net.conn.state();
        let shown = |cap: &String| match state.offered_caps.get(cap) {
            Some(Some(value)) => format!("{cap}={value}"),
            _ => cap.clone(),
        };
        let enabled: Vec<String> = state.caps.iter().map(shown).collect();
        let other: Vec<String> = state
            .offered_caps
            .keys()
            .filter(|cap| !state.caps.contains(*cap))
            .map(shown)
            .collect();
        let host = net.host.clone();
        let mut lines = vec![if enabled.is_empty() {
            format!("No capabilities enabled on {host}.")
        } else {
            format!(
                "Capabilities enabled on {host} ({}): {}",
                enabled.len(),
                enabled.join(" ")
            )
        }];
        if !other.is_empty() {
            lines.push(format!(
                "Offered but not enabled ({}): {}",
                other.len(),
                other.join(" ")
            ));
        }
        for line in lines {
            self.push_current(Line::event(line));
        }
    }

    // ---------------------------------------------------------- notify list

    /// Add `nick` to the notify list (watched on `networks`; empty: all), or
    /// remove it; save it and tell the connections. Whether it worked.
    fn notify_edit(
        &mut self,
        nick: &str,
        networks: &[String],
        add: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(paths) = self.paths.clone() else {
            self.push_current(Line::error(
                "No configuration folder: the notify list can't be saved.",
            ));
            return false;
        };
        let result = sanirc_config::edit_notify(&paths, |doc| {
            if add {
                doc.set_notify(nick, networks)
            } else {
                doc.remove_notify(nick).map(|_| ())
            }
        });
        match result {
            Ok(file) => {
                self.config.notify = file;
                self.sync_notify(cx);
                true
            }
            Err(e) => {
                self.push_current(Line::error(e));
                false
            }
        }
    }

    /// Bring every connection's watched nicks in line with the notify list.
    fn sync_notify(&mut self, cx: &mut Context<Self>) {
        let same = |a: &String, b: &String| a.eq_ignore_ascii_case(b);
        for ni in 0..self.networks.len() {
            let net = &self.networks[ni];
            let new = self.config.notify.nicks_for(net.spec.name.as_deref());
            let old = net.spec.client.notify.clone();
            let added: Vec<String> = new
                .iter()
                .filter(|n| !old.iter().any(|o| same(o, n)))
                .cloned()
                .collect();
            let removed: Vec<String> = old
                .iter()
                .filter(|o| !new.iter().any(|n| same(o, n)))
                .cloned()
                .collect();
            self.networks[ni].spec.client.notify = new;
            for nick in removed {
                let key = self.networks[ni].conn.state().key(nick.as_bytes());
                self.networks[ni].notify.remove(&key);
                self.send(ni, ClientCommand::NotifyRemove(nick), cx);
            }
            for nick in added {
                self.send(ni, ClientCommand::NotifyAdd(nick), cx);
            }
        }
    }

    /// Per notify entry: on each open network it applies to, what is known.
    fn notify_rows(&self) -> Vec<NotifyRow> {
        let mut rows = Vec::new();
        for entry in &self.config.notify.entries {
            let mut any = false;
            for (ni, net) in self.networks.iter().enumerate() {
                if !entry.applies_to(net.spec.name.as_deref()) {
                    continue;
                }
                any = true;
                let key = net.conn.state().key(entry.nick.as_bytes());
                rows.push(NotifyRow {
                    nick: entry.nick.clone(),
                    network: Some((ni, net.label().to_string())),
                    state: net.notify.get(&key).cloned(),
                    online: net.is_online(),
                });
            }
            if !any {
                rows.push(NotifyRow {
                    nick: entry.nick.clone(),
                    network: None,
                    state: None,
                    online: false,
                });
            }
        }
        rows
    }

    fn open_notify_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = match &self.notify_view {
            Some(input) => input.clone(),
            None => {
                let input = cx.new(|cx| TextInput::new("nick to add", cx).with_tab_stop());
                self.notify_view = Some(input.clone());
                input
            }
        };
        window.focus(&input.focus_handle(cx));
        cx.notify();
    }

    fn close_notify_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notify_view = None;
        self.focus_input(window, cx);
        cx.notify();
    }

    /// The view's "Add" (`current_only`: just on the current network).
    fn notify_add_from_view(&mut self, current_only: bool, cx: &mut Context<Self>) {
        let Some(input) = self.notify_view.clone() else {
            return;
        };
        let nick = input.read(cx).text().trim().to_string();
        if nick.is_empty() || nick.contains(' ') {
            return;
        }
        let networks: Vec<String> = if current_only {
            self.current_net()
                .and_then(|ni| self.networks[ni].spec.name.clone())
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        if self.notify_edit(&nick, &networks, true, cx) {
            input.update(cx, |i, cx| i.set_text("", cx));
        }
    }

    /// The notify list overlay: the nicks with their state per network, with
    /// Query, WHOIS and Remove, and a field to add one.
    fn render_notify_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.notify_view.clone()?;
        let current = self
            .current_net()
            .and_then(|ni| self.networks[ni].spec.name.clone());
        let button = |id: SharedString, label: SharedString, enabled: bool| {
            ui::button(id, label).disabled(!enabled)
        };
        let mut add_row = ui::bar(ui::Edge::Bottom)
            .child(ui::text_box(input.clone(), false, false).flex_1())
            .child(button("notify-add".into(), "Add".into(), true).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| this.notify_add_from_view(false, cx)),
            ));
        if let Some(net) = current {
            add_row = add_row.child(
                button(
                    "notify-add-here".into(),
                    format!("Add, only on {net}").into(),
                    true,
                )
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.notify_add_from_view(true, cx)),
                ),
            );
        }
        let rows = self.notify_rows();
        let mut table = div()
            .flex()
            .flex_col()
            .px(ui::BAR_X)
            .py(ui::BAR_Y)
            .gap(ui::INLINE);
        if rows.is_empty() {
            table = table.child(div().text_color(theme::dim()).child(
                "Nobody yet. Add a nick above, or with \"Add to notify list\" in a nick's menu.",
            ));
        }
        for (i, row) in rows.into_iter().enumerate() {
            let status = row.status();
            let online = row.state.as_ref().and_then(|s| s.online) == Some(true);
            let net_label = row
                .network
                .as_ref()
                .map_or_else(|| "—".to_string(), |(_, n)| n.clone());
            let ni = row.network.as_ref().map(|(ni, _)| *ni);
            let (q_nick, w_nick, r_nick) = (row.nick.clone(), row.nick.clone(), row.nick.clone());
            table = table.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(ui::INLINE)
                    .child(
                        div()
                            .w(px(160.))
                            .overflow_hidden()
                            .text_color(theme::nick_color(row.nick.as_bytes()))
                            .child(row.nick.clone()),
                    )
                    .child(div().w(px(140.)).overflow_hidden().child(net_label))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(if online {
                                theme::accent()
                            } else {
                                theme::dim()
                            })
                            .child(status),
                    )
                    .child(
                        button(format!("nq{i}").into(), "Query".into(), ni.is_some()).on_click(
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                if let Some(ni) = ni {
                                    let bi =
                                        this.open_buffer(ni, BufferKind::Query, q_nick.as_bytes());
                                    let sel = this.selection_for(ni, bi);
                                    this.set_selection(sel);
                                    this.close_notify_view(window, cx);
                                }
                            }),
                        ),
                    )
                    .child(
                        button(
                            format!("nw{i}").into(),
                            "WHOIS".into(),
                            ni.is_some() && row.online,
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                if let Some(ni) = ni.filter(|&ni| this.networks[ni].is_online()) {
                                    this.send_typed(ni, &format!("WHOIS {w_nick}"), cx);
                                }
                            },
                        )),
                    )
                    .child(
                        button(format!("nr{i}").into(), "Remove".into(), true).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.notify_edit(&r_nick, &[], false, cx);
                            }),
                        ),
                    ),
            );
        }
        let fade = Animation::new(Duration::from_millis(150)).with_easing(ease_in_out);
        Some(
            div()
                .id("notify-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(hsla(0., 0., 0., 0.5))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        this.close_notify_view(window, cx)
                    }),
                )
                .child(
                    div()
                        .id("notify-view")
                        .key_context("NotifyView")
                        .on_action(cx.listener(|this, _: &CloseSettings, window, cx| {
                            this.close_notify_view(window, cx)
                        }))
                        .on_action(cx.listener(|this, _: &Submit, _, cx| {
                            this.notify_add_from_view(false, cx)
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .w_full()
                        .max_w(px(820.))
                        .max_h(relative(0.8))
                        .mx_4()
                        .flex()
                        .flex_col()
                        .bg(theme::panel())
                        .text_color(theme::text())
                        .border_1()
                        .border_color(theme::border())
                        .rounded_lg()
                        .shadow_lg()
                        .overflow_hidden()
                        .child(ui::panel_header(
                            "Notify list",
                            "notify-close",
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.close_notify_view(window, cx)
                            }),
                        ))
                        .child(add_row)
                        .child(
                            div()
                                .id("notify-rows")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(table),
                        ),
                )
                .with_animation("notify-fade", fade, |el, t| el.opacity(t))
                .into_any_element(),
        )
    }

    /// `/notify` without a nick: the list, with what is known.
    fn show_notify_list(&mut self) {
        let rows = self.notify_rows();
        if rows.is_empty() {
            return self.push_current(Line::event(
                "The notify list is empty. /notify <nick> adds a nick, or use View → Notify list.",
            ));
        }
        let lines: Vec<String> = rows
            .iter()
            .map(|r| match &r.network {
                Some((_, net)) => format!("{} on {net}: {}", r.nick, r.status()),
                None => format!("{}: no open network it applies to", r.nick),
            })
            .collect();
        for line in lines {
            self.push_current(Line::event(line));
        }
    }

    fn show_help(&mut self) {
        self.push_current(Line::event(format!("Commands: /{}", COMMANDS.join(" /"))));
        self.push_current(Line::event(
            "/connect <network> uses your network list (/settings to edit it); /server <host> connects anywhere.",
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
        self.show_scrollbar(cx);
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
                // Closed on purpose: don't reopen its buffers next time.
                if let Some(name) = &self.networks[ni].spec.name {
                    self.session
                        .network
                        .retain(|n, _| !n.eq_ignore_ascii_case(name));
                }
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
            .on_action(
                cx.listener(|this, _: &OpenNotifyList, window, cx| {
                    this.open_notify_view(window, cx)
                }),
            )
            .on_action(run(cx, |this, _: &ListNetworks, _, _| this.list_networks()))
            .on_action(run(cx, |this, _: &ReloadConfig, _, cx| {
                this.reload_config(cx)
            }))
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
            .on_action(run(cx, |this, a: &SetJoinPart, _, _| {
                this.set_channel_joinpart(a.mode.as_deref().and_then(JoinPartMode::from_name))
            }))
            .on_action(run(cx, |this, _: &OpenSettings, window, cx| {
                this.open_settings(Section::Identity, window, cx)
            }))
            .on_action(run(cx, |this, _: &OpenNetworkSettings, window, cx| {
                this.open_network_settings(window, cx)
            }))
            .on_action(run(cx, |this, a: &EditNetwork, window, cx| {
                match this.config.networks.find(&a.name) {
                    Some(entry) => {
                        let section = Section::Network(entry.name.clone());
                        this.open_settings(section, window, cx)
                    }
                    None => this.push_current(Line::error(format!(
                        "No network named {}. Networks: Settings → Networks.",
                        a.name
                    ))),
                }
            }))
            .on_action(cx.listener(Self::quit))
    }

    fn quit(&mut self, _: &Quit, _window: &mut Window, cx: &mut Context<Self>) {
        for ni in 0..self.networks.len() {
            self.quit_now(ni, None);
        }
        // Lets the QUIT lines reach the raw log before it is closed.
        for ni in 0..self.networks.len() {
            self.drive(ni, cx);
        }
        self.shutdown();
        cx.quit();
    }

    /// Before the app exits: save the open channels and queries, and flush
    /// and close the logs. Runs once.
    pub fn shutdown(&mut self) {
        if std::mem::replace(&mut self.shut_down, true) {
            return;
        }
        self.save_session();
        if let Some(mut logger) = self.logger.take() {
            logger.shutdown();
        }
        log::info!("shut down");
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
                    MenuItem::action("Settings…", OpenSettings),
                    MenuItem::action("Networks…", OpenNetworkSettings),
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
                let mut items = vec![
                    MenuItem::action("Reconnect", Reconnect).disabled(net.is_none()),
                    MenuItem::action("Disconnect", Disconnect).disabled(!busy),
                    MenuItem::action("Raw log", ShowRawLog).disabled(net.is_none()),
                    MenuItem::action("Capabilities", run("/caps".into())).disabled(!online),
                    MenuItem::action("Become operator", run("/oper".into()))
                        .disabled(!net.is_some_and(Network::can_oper)),
                    MenuItem::action("Add certificate to account", run(ADD_CERT.into()))
                        .disabled(!net.is_some_and(Network::can_add_cert)),
                ];
                if let Some(ni) = self.current_net().filter(|_| online) {
                    items.push(MenuItem::separator());
                    items.extend(self.mode_items(ni));
                }
                items.extend([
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
                ]);
                items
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
                MenuItem::action("Notify list…", OpenNotifyList),
                MenuItem::separator(),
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
                MenuItem::action("Networks…", OpenNetworkSettings),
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
                let mut items = vec![
                    MenuItem::action("Reconnect", Reconnect),
                    MenuItem::action("Disconnect", Disconnect).disabled(!busy),
                    MenuItem::action("Raw log", ShowRawLog),
                    MenuItem::action("Capabilities", run("/caps".into())).disabled(!online),
                    MenuItem::action("Become operator", run("/oper".into()))
                        .disabled(!net.can_oper()),
                    MenuItem::action("Add certificate to account", run(ADD_CERT.into()))
                        .disabled(!net.can_add_cert()),
                ];
                if online {
                    items.push(MenuItem::separator());
                    items.extend(self.mode_items(ni));
                }
                items.extend([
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
                ]);
                return items;
            }
            BufferKind::Channel => {
                let name = net.decode(&b.target);
                let mut items = vec![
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
                ];
                items.extend(self.joinpart_menu(ni, bi));
                items
            }
            BufferKind::Query => {
                let nick = net.decode(&b.target);
                vec![MenuItem::action("Whois", run(format!("/whois {nick}"))).disabled(!online)]
            }
            BufferKind::Raw | BufferKind::Status | BufferKind::ServerNotices => Vec::new(),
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
                if self.config.notify.find(nick).is_some() {
                    "Remove from notify list"
                } else {
                    "Add to notify list"
                },
                run(format!("/notify {nick}")),
            ),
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
                        MenuItem::action("Kick", run(format!("/kick {nick}"))),
                    ],
                )
                .disabled(!can_op),
            );
            // Every kind of mask, shown as it is, to ban with or without a kick.
            let (user, host) = match mask
                .and_then(|m| m.split_once('!'))
                .and_then(|(_, uh)| uh.split_once('@'))
            {
                Some((user, host)) => (Some(user), Some(host)),
                None => (None, None),
            };
            let masks = banmask::all_masks(nick, user, host);
            let mut ban = vec![MenuItem::header("Ban")];
            ban.extend(
                masks
                    .iter()
                    .map(|m| MenuItem::action(m.clone(), run(format!("/ban {m}")))),
            );
            ban.push(MenuItem::separator());
            ban.push(MenuItem::header("Kick and ban"));
            ban.extend(
                masks
                    .iter()
                    .map(|m| MenuItem::action(m.clone(), run(format!("/ban {m}\n/kick {nick}")))),
            );
            items.push(MenuItem::submenu("Ban", ban).disabled(!can_op));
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
                        BufferKind::Raw | BufferKind::ServerNotices => net.is_online(),
                        _ => true,
                    };
                    (b.title.clone(), 1, active)
                };
                let sel = self.selection_for(ni, bi);
                items.push(self.sidebar_item(ix, sel, label, indent, b.activity, active, cx));
                ix += 1;
            }
        }
        // The resize handle is outside the scrolling list, so it stays put.
        div()
            .relative()
            .flex_none()
            .w(px(self.layout.sidebar_width))
            .child(
                div()
                    .id("sidebar")
                    .size_full()
                    .flex()
                    .flex_col()
                    .py_1()
                    .bg(theme::panel())
                    .border_r_1()
                    .border_color(theme::border())
                    .overflow_y_scroll()
                    .children(items),
            )
            .child(
                self.resize_handle(Pane::Sidebar, cx)
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0(),
            )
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

    /// List item `ix` of the scrollback: the line, nothing (a hidden or
    /// collapsed line), or the summary of the run it starts (and below it the
    /// line, when the run is expanded).
    fn render_line(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let buf = self.current_buffer();
        if ix >= buf.lines.len() || buf.hidden(ix) {
            return div().into_any_element();
        }
        let item = div().relative().flex().flex_col().w_full();
        let item = match buf.summary(ix) {
            None => item.child(self.line_row(ix, window)),
            Some((run, expanded)) => item
                .child(self.summary_row(ix, run, expanded, cx))
                .when(expanded, |d| d.child(self.line_row(ix, window))),
        };
        // Records where the item was painted, for the scroll bar.
        let painted = self.painted.clone();
        item.child(
            canvas(
                move |bounds, _, _| painted.borrow_mut().push((ix, bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
    }

    /// The line that sums up the run `run` of the current buffer, which starts
    /// at line `ix`: time, a chevron, who joined, left or quit. A click expands
    /// or collapses it.
    fn summary_row(
        &self,
        ix: usize,
        run: Range<usize>,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let buf = self.current_buffer();
        let id = buf.line_id(ix);
        let cm = self
            .current()
            .map(|(ni, _)| self.networks[ni].conn.state().casemapping());
        let fold = |nick: &str| match cm {
            Some(cm) => String::from_utf8_lossy(&cm.fold(nick.as_bytes())).into_owned(),
            None => nick.to_ascii_lowercase(),
        };
        let text = runs::summarize(
            buf.lines
                .range(run.clone())
                .filter_map(|l| l.event.as_ref()),
            fold,
        );
        // The first unseen line is inside: the marker goes above the summary.
        let ids = buf.line_id(run.start)..buf.line_id(run.end);
        let marker = !expanded && buf.marker.is_some_and(|m| ids.contains(&m));
        div()
            .id(("run", id as usize))
            .relative()
            .flex()
            .flex_row()
            .w_full()
            .gap_2()
            .px_3()
            .py(px(1.))
            .text_color(theme::dim())
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(theme::selection()))
            .child(div().flex_none().child(buf.lines[ix].time_text()))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .w(px(self.layout.nick_width))
                    .child(if expanded { "▾" } else { "▸" }),
            )
            .child(div().flex_1().min_w_0().child(text))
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.current_buffer_mut().toggle_run(id);
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// One line of the current buffer as it is drawn: time, nick column, body.
    fn line_row(&self, ix: usize, window: &mut Window) -> AnyElement {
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
            _ if line.delivery == Delivery::Failed => theme::error(),
            LineKind::Event => theme::dim(),
            LineKind::Raw => theme::text(),
            LineKind::Error => theme::error(),
            _ => theme::text(),
        };
        // Ours without a confirmation from the server (yet): dimmed.
        let dimmed = matches!(line.delivery, Delivery::Late | Delivery::Unconfirmed);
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
            .when(dimmed, |d| d.opacity(0.45))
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
                    .w(px(self.layout.nick_width))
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
        let handle = self
            .resize_handle(Pane::Userlist, cx)
            .absolute()
            .top_0()
            .bottom_0()
            .left_0();
        Some(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(self.layout.userlist_width))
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
                .child(handle)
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
        // Typing notifications queued without a context go out now.
        if std::mem::take(&mut self.typing_flush) {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |ws, cx| {
                    for ni in 0..ws.networks.len() {
                        ws.drive(ni, cx);
                    }
                });
            })
            .detach();
        }
        // While someone is shown typing, redraw so lapsed entries go away.
        let anyone_typing = self.networks.iter().any(|n| !n.typing.is_empty());
        if anyone_typing && self.typing_repaint.is_none() {
            self.typing_repaint = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |ws, cx| {
                    let now = Instant::now();
                    for net in &mut ws.networks {
                        for list in net.typing.values_mut() {
                            list.retain(|t| t.until > now);
                        }
                        net.typing.retain(|_, list| !list.is_empty());
                    }
                    ws.typing_repaint = None;
                    cx.notify();
                });
            }));
        }
        let list_state = self.current_buffer().list.clone();
        let userlist = self.render_userlist(cx);
        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus_handle);
        let main = self
            .register_actions(root, cx)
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
                                            .children(self.render_status_strip(cx))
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
                                                    .on_scroll_wheel(cx.listener(
                                                        |this, _: &ScrollWheelEvent, _, cx| {
                                                            this.show_scrollbar(cx)
                                                        },
                                                    ))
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
                                                    )
                                                    .child(self.nick_resize_handle(cx))
                                                    .child(self.scrollbar(cx)),
                                            ),
                                    )
                                    .children(userlist),
                            )
                            .children(self.render_paste_prompt(cx))
                            .child(self.render_input_bar()),
                    ),
            )
            .when(self.resizing.is_some(), |d| {
                d.child(self.resize_overlay(cx))
            })
            .children(self.render_menu(window, cx));
        // The settings overlay sits beside the workspace, not inside it, so
        // the chat input's key bindings don't apply while it is open.
        div()
            .size_full()
            .relative()
            .text_color(theme::text())
            .font_family(theme::font_family())
            .text_size(px(14.))
            .child(main)
            .children(self.render_settings(cx))
            .children(self.render_notify_view(cx))
            .child(self.dialogs.clone())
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

/// The name a network's logs and history are filed under: its name in
/// `networks.toml`, or the host of an ad-hoc connection.
fn log_name(net: &Network) -> String {
    let spec = &net.spec;
    spec.log_folder
        .clone()
        .or_else(|| spec.name.clone())
        .unwrap_or_else(|| net.host.clone())
}

/// Seconds since the Unix epoch, for STS policy expiry.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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

/// The operating system as people name it, for the VERSION reply.
fn os_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        "freebsd" => "FreeBSD",
        other => other,
    }
}

/// Our modes and host for the status strip: `+ix · host`, either alone, or
/// `None` with neither known.
fn own_status(net: &Network) -> Option<String> {
    let st = net.conn.state();
    let modes = st.user_mode_string();
    let host = st
        .me()
        .and_then(|u| u.host.as_deref())
        .map(|h| net.decode(h));
    match (modes.is_empty(), host) {
        (true, None) => None,
        (true, Some(host)) => Some(host),
        (false, None) => Some(modes),
        (false, Some(host)) => Some(format!("{modes} · {host}")),
    }
}

/// "bob", "bob and carol", "bob, carol and dave", "bob, carol and 3 others".
fn name_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} others", rest.len()),
    }
}
