//! App actions and their default key bindings.
//!
//! Everything the user can trigger from a key, menu or (later) a button is an
//! action here, so menus can show the bound shortcut and the keymap stays the
//! single source for it. Defaults follow `docs/client/features/keybindings.md`.

use gpui::{Action, App, KeyBinding, actions};

use crate::input;

actions!(
    sanirc,
    [
        // Input line.
        Submit,
        HistoryPrev,
        HistoryNext,
        Complete,
        // Buffers.
        NextBuffer,
        PrevBuffer,
        JumpToActivity,
        CloseBuffer,
        ClearBuffer,
        ClearSelection,
        CopySelection,
        ResetMarker,
        JumpToMarker,
        // Scrollback.
        ScrollPageUp,
        ScrollPageDown,
        ScrollLineUp,
        ScrollLineDown,
        ScrollToTop,
        ScrollToBottom,
        // Networks.
        NewConnection,
        Reconnect,
        Disconnect,
        ShowRawLog,
        OpenNotifyList,
        ListNetworks,
        ReloadConfig,
        OpenConfigFolder,
        // View.
        ToggleUserList,
        ToggleFullscreen,
        ToggleMenuBar,
        // Settings.
        OpenSettings,
        OpenNetworkSettings,
        CloseSettings,
        SaveSettings,
        FocusNextField,
        FocusPrevField,
        NextFormPage,
        PrevFormPage,
        // App.
        ShowHelp,
        ShowTestBuffer,
        About,
        Quit,
    ]
);

/// Select the n-th entry of the buffer list (0-based, status buffer first).
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct SwitchToBuffer {
    pub index: usize,
}

/// Open the n-th menu of the menu bar with its first item highlighted.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct OpenMenuBar {
    pub index: usize,
}

/// Run lines as if typed into the input: `/command args` or text to send.
/// Several lines are separated by `\n`.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct RunCommand {
    pub command: String,
}

/// Insert text at the input cursor and focus the input.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct InsertText {
    pub text: String,
}

/// Open a URL with the system handler.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct OpenUrl {
    pub url: String,
}

/// Switch to a channel of the current network, joining it if needed.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct OpenChannel {
    pub name: String,
}

/// Put text on the clipboard.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct CopyText {
    pub text: String,
}

/// How the current channel shows join, part, quit and nick change lines
/// (`channels.toml`): a `JoinPartMode` name, or `None` for the network's
/// setting.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct SetJoinPart {
    pub mode: Option<String>,
}

/// Replace the input contents (cursor at the end) and focus it, e.g. `/join #`
/// for a "Join channel…" entry until there are dialogs.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct SetInput {
    pub text: String,
}

/// Open the settings at one network's page (`/settings <network>`).
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct EditNetwork {
    pub name: String,
}

/// A choice in a form's dropdown: set `field` to `value`.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = sanirc, no_json)]
pub struct SetOption {
    pub field: String,
    pub value: String,
}

/// Menu bar titles and their Alt+letter keys (the underlined first letter).
pub const MENU_BAR: [(&str, char); 5] = [
    ("sanirc", 's'),
    ("Network", 'n'),
    ("Buffer", 'b'),
    ("View", 'v'),
    ("Help", 'h'),
];

/// The modifier for moving by words in text: Ctrl, or Alt on macOS (where
/// inside a text input it then wins over Alt+arrow for switching buffers).
const WORD: &str = if cfg!(target_os = "macos") {
    "alt"
} else {
    "ctrl"
};

pub fn bind_keys(cx: &mut App) {
    let ti = Some("TextInput");
    let ws = Some("Workspace");
    let settings = Some("Settings");
    let mut bindings = vec![
        // Text input editing.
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
        KeyBinding::new("shift-home", input::SelectHome, ti),
        KeyBinding::new("shift-end", input::SelectEnd, ti),
        KeyBinding::new(&format!("{WORD}-left"), input::WordLeft, ti),
        KeyBinding::new(&format!("{WORD}-right"), input::WordRight, ti),
        KeyBinding::new(&format!("{WORD}-shift-left"), input::SelectWordLeft, ti),
        KeyBinding::new(&format!("{WORD}-shift-right"), input::SelectWordRight, ti),
        KeyBinding::new(&format!("{WORD}-backspace"), input::DeleteWordLeft, ti),
        KeyBinding::new(&format!("{WORD}-delete"), input::DeleteWordRight, ti),
        // Input line.
        KeyBinding::new("enter", Submit, ws),
        KeyBinding::new("up", HistoryPrev, ws),
        KeyBinding::new("down", HistoryNext, ws),
        KeyBinding::new("tab", Complete, ws),
        // Copy the scrollback selection when the input has none.
        KeyBinding::new("secondary-c", input::Copy, ws),
        KeyBinding::new("escape", ClearSelection, ws),
        // Buffers.
        KeyBinding::new("secondary-pagedown", NextBuffer, ws),
        KeyBinding::new("secondary-pageup", PrevBuffer, ws),
        KeyBinding::new("alt-right", NextBuffer, ws),
        KeyBinding::new("alt-left", PrevBuffer, ws),
        KeyBinding::new("alt-down", NextBuffer, ws),
        KeyBinding::new("alt-up", PrevBuffer, ws),
        KeyBinding::new("alt-a", JumpToActivity, ws),
        KeyBinding::new("secondary-w", CloseBuffer, ws),
        KeyBinding::new("secondary-l", ClearBuffer, ws),
        KeyBinding::new("secondary-m", ResetMarker, ws),
        KeyBinding::new("secondary-shift-m", JumpToMarker, ws),
        // Scrollback.
        KeyBinding::new("pageup", ScrollPageUp, ws),
        KeyBinding::new("pagedown", ScrollPageDown, ws),
        KeyBinding::new("shift-pageup", ScrollLineUp, ws),
        KeyBinding::new("shift-pagedown", ScrollLineDown, ws),
        KeyBinding::new("secondary-home", ScrollToTop, ws),
        KeyBinding::new("secondary-end", ScrollToBottom, ws),
        // Networks, view, app.
        KeyBinding::new("secondary-n", NewConnection, ws),
        KeyBinding::new("secondary-h", ToggleUserList, ws),
        KeyBinding::new("f11", ToggleFullscreen, ws),
        KeyBinding::new("f9", ToggleMenuBar, ws),
        KeyBinding::new("f10", OpenMenuBar { index: 0 }, ws),
        KeyBinding::new("f1", ShowHelp, ws),
        KeyBinding::new("secondary-,", OpenSettings, ws),
        // The settings overlay (outside the Workspace context, so the chat
        // input's keys don't apply there).
        KeyBinding::new("escape", CloseSettings, settings),
        KeyBinding::new("tab", FocusNextField, settings),
        KeyBinding::new("shift-tab", FocusPrevField, settings),
        KeyBinding::new("secondary-s", SaveSettings, settings),
        KeyBinding::new("secondary-pagedown", NextFormPage, settings),
        KeyBinding::new("secondary-pageup", PrevFormPage, settings),
        // Modal dialogs: Enter presses the default button, Escape the cancel one.
        KeyBinding::new("enter", Submit, Some("Dialog")),
        KeyBinding::new("escape", CloseSettings, Some("Dialog")),
        KeyBinding::new("tab", FocusNextField, Some("Dialog")),
        KeyBinding::new("shift-tab", FocusPrevField, Some("Dialog")),
        // The notify list view.
        KeyBinding::new("escape", CloseSettings, Some("NotifyView")),
        KeyBinding::new("enter", Submit, Some("NotifyView")),
        KeyBinding::new("secondary-q", Quit, None),
    ];
    // Alt+1 … Alt+9, Alt+0: buffers 1–10.
    for n in 0..10 {
        let key = format!("alt-{}", (n + 1) % 10);
        bindings.push(KeyBinding::new(&key, SwitchToBuffer { index: n }, ws));
    }
    // Alt+<letter> opens the menu bar menu with that underlined letter.
    for (index, (_, key)) in MENU_BAR.iter().enumerate() {
        let key = format!("alt-{key}");
        bindings.push(KeyBinding::new(&key, OpenMenuBar { index }, ws));
    }
    cx.bind_keys(bindings);
}
