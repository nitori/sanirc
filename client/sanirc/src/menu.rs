//! Popup menus: context menus, and later the drop-downs of the menu bar.
//!
//! GPUI only has native menus on macOS, so we draw our own. A `PopupMenu` is one
//! entity holding the whole item tree; open submenus are extra panels beside
//! their parent row. Items carry actions, which the owner dispatches when an
//! item is chosen (`MenuEvent::Activate`), so menus and key bindings share one
//! code path and menus can show the bound shortcut.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Action, App, Bounds, Context, Corner, EventEmitter, FocusHandle, Focusable, KeyBinding,
    MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Window, actions, anchored,
    canvas, div, prelude::*, px, relative,
};

use crate::theme;

actions!(
    menu,
    [
        SelectNext,
        SelectPrev,
        Confirm,
        Cancel,
        OpenSubmenu,
        CloseSubmenu
    ]
);

const ROW_HEIGHT: f32 = 24.;
const SEPARATOR_HEIGHT: f32 = 9.;
const PADDING: f32 = 4.;
const BORDER: f32 = 1.;
/// The narrowest a submenu (and the top panel, by default) is.
const SUBMENU_MIN_WIDTH: f32 = 180.;
/// Distance kept from the window's edges.
const EDGE: f32 = 4.;

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Menu");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("up", SelectPrev, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new("space", Confirm, ctx),
        KeyBinding::new("escape", Cancel, ctx),
        KeyBinding::new("right", OpenSubmenu, ctx),
        KeyBinding::new("left", CloseSubmenu, ctx),
    ]);
}

pub enum MenuItem {
    Action {
        label: SharedString,
        action: Box<dyn Action>,
        disabled: bool,
        checked: Option<bool>,
    },
    Submenu {
        label: SharedString,
        items: Vec<MenuItem>,
        disabled: bool,
    },
    Separator,
    /// A dim, non-selectable title for the section below it.
    Header(SharedString),
}

impl MenuItem {
    pub fn action(label: impl Into<SharedString>, action: impl Action) -> Self {
        Self::Action {
            label: label.into(),
            action: Box::new(action),
            disabled: false,
            checked: None,
        }
    }

    pub fn submenu(label: impl Into<SharedString>, items: Vec<MenuItem>) -> Self {
        Self::Submenu {
            label: label.into(),
            items,
            disabled: false,
        }
    }

    pub fn separator() -> Self {
        Self::Separator
    }

    pub fn header(label: impl Into<SharedString>) -> Self {
        Self::Header(label.into())
    }

    pub fn disabled(mut self, value: bool) -> Self {
        match &mut self {
            Self::Action { disabled, .. } | Self::Submenu { disabled, .. } => *disabled = value,
            Self::Separator | Self::Header(_) => {}
        }
        self
    }

    /// Show a check mark (`Some(true)`) or the empty check column (`Some(false)`).
    pub fn checked(mut self, value: bool) -> Self {
        if let Self::Action { checked, .. } = &mut self {
            *checked = Some(value);
        }
        self
    }

    fn selectable(&self) -> bool {
        match self {
            Self::Action { disabled, .. } | Self::Submenu { disabled, .. } => !disabled,
            Self::Separator | Self::Header(_) => false,
        }
    }

    fn height(&self) -> f32 {
        match self {
            Self::Separator => SEPARATOR_HEIGHT,
            _ => ROW_HEIGHT,
        }
    }
}

pub enum MenuEvent {
    /// An item was chosen. The owner closes the menu and dispatches the action.
    Activate(Box<dyn Action>),
    Dismiss,
    /// Left/Right past the top level: a menu bar opens the neighbouring menu.
    Neighbor(isize),
}

pub struct PopupMenu {
    items: Vec<MenuItem>,
    focus_handle: FocusHandle,
    /// One entry per visible panel: the highlighted row in it. Panel `k + 1` is
    /// the submenu highlighted in panel `k`.
    levels: Vec<Option<usize>>,
    /// Minimum width of the top panel (e.g. the width of a dropdown's box).
    min_width: Pixels,
    /// Where each panel was drawn last (window coordinates), by level: a
    /// submenu opens on the left of its parent when the right has no room.
    drawn: Rc<RefCell<Vec<Option<Bounds<Pixels>>>>>,
}

impl EventEmitter<MenuEvent> for PopupMenu {}

impl Focusable for PopupMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PopupMenu {
    pub fn new(items: Vec<MenuItem>, cx: &mut Context<Self>) -> Self {
        Self {
            items,
            focus_handle: cx.focus_handle(),
            levels: vec![None],
            min_width: px(SUBMENU_MIN_WIDTH),
            drawn: Rc::default(),
        }
    }

    /// At least this wide (never narrower than the default).
    pub fn with_min_width(mut self, width: Pixels) -> Self {
        self.min_width = self.min_width.max(width);
        self
    }

    /// Highlight item `index` of the top panel, if it can be selected.
    pub fn with_highlighted(mut self, index: usize) -> Self {
        if self.items.get(index).is_some_and(MenuItem::selectable) {
            self.levels[0] = Some(index);
        }
        self
    }

    /// Items shown in panel `k`.
    fn panel_items(&self, k: usize) -> &[MenuItem] {
        let mut items = &self.items[..];
        for level in &self.levels[..k] {
            match level.and_then(|i| items.get(i)) {
                Some(MenuItem::Submenu { items: sub, .. }) => items = sub,
                _ => return &[],
            }
        }
        items
    }

    fn deepest(&self) -> usize {
        self.levels.len() - 1
    }

    fn hover(&mut self, k: usize, i: usize, cx: &mut Context<Self>) {
        // Already highlighted: keep any deeper panels open.
        if self.levels.get(k) == Some(&Some(i)) {
            return;
        }
        let Some(item) = self.panel_items(k).get(i) else {
            return;
        };
        let selectable = item.selectable();
        let submenu = matches!(item, MenuItem::Submenu { .. });
        self.levels.truncate(k + 1);
        self.levels[k] = selectable.then_some(i);
        if selectable && submenu {
            self.levels.push(None);
        }
        cx.notify();
    }

    fn select_next(&mut self, delta: isize, cx: &mut Context<Self>) {
        let k = self.deepest();
        let items = self.panel_items(k);
        let n = items.len() as isize;
        if n == 0 {
            return;
        }
        let mut i = match self.levels[k] {
            Some(i) => i as isize,
            None if delta > 0 => -1,
            None => n,
        };
        for _ in 0..n {
            i = (i + delta).rem_euclid(n);
            if items[i as usize].selectable() {
                self.levels[k] = Some(i as usize);
                cx.notify();
                return;
            }
        }
    }

    /// Highlight the first selectable item of the deepest panel.
    pub fn select_first(&mut self, cx: &mut Context<Self>) {
        let k = self.deepest();
        self.levels[k] = self.panel_items(k).iter().position(MenuItem::selectable);
        cx.notify();
    }

    fn open_submenu(&mut self, cx: &mut Context<Self>) {
        let k = self.deepest();
        match self.levels[k] {
            Some(i) => match self.panel_items(k).get(i) {
                Some(MenuItem::Submenu { items, .. }) => {
                    let first = items.iter().position(MenuItem::selectable);
                    self.levels.push(first);
                    cx.notify();
                }
                _ => cx.emit(MenuEvent::Neighbor(1)),
            },
            // A submenu opened by hovering: step into it.
            None if k > 0 => self.select_first(cx),
            None => cx.emit(MenuEvent::Neighbor(1)),
        }
    }

    fn close_submenu(&mut self, cx: &mut Context<Self>) -> bool {
        if self.levels.len() > 1 {
            self.levels.pop();
            cx.notify();
            true
        } else {
            false
        }
    }

    fn activate(&mut self, k: usize, i: usize, cx: &mut Context<Self>) {
        match self.panel_items(k).get(i) {
            Some(MenuItem::Action {
                action,
                disabled: false,
                ..
            }) => cx.emit(MenuEvent::Activate(action.boxed_clone())),
            Some(MenuItem::Submenu {
                disabled: false, ..
            }) => {
                self.levels.truncate(k + 1);
                self.levels[k] = Some(i);
                self.open_submenu(cx);
            }
            _ => {}
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        // With a hovered-open submenu and nothing highlighted in it, Enter acts
        // on the submenu row in the parent.
        let mut k = self.deepest();
        if self.levels[k].is_none() && k > 0 {
            self.levels.pop();
            k -= 1;
        }
        if let Some(i) = self.levels[k] {
            self.activate(k, i, cx);
        }
    }

    fn render_panel(&self, k: usize, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let items = self.panel_items(k);
        let check_column = items.iter().any(|i| {
            matches!(
                i,
                MenuItem::Action {
                    checked: Some(_),
                    ..
                }
            )
        });
        let highlighted = self.levels.get(k).copied().flatten();

        let mut panel = div()
            .relative()
            .flex()
            .flex_col()
            .min_w(if k == 0 {
                self.min_width
            } else {
                px(SUBMENU_MIN_WIDTH)
            })
            .py(px(PADDING))
            .bg(theme::panel())
            .border(px(BORDER))
            .border_color(theme::border())
            .rounded_md()
            .shadow_lg()
            .occlude();

        for (i, item) in items.iter().enumerate() {
            let row = match item {
                MenuItem::Separator => div()
                    .h(px(SEPARATOR_HEIGHT))
                    .flex()
                    .items_center()
                    .child(div().h(px(1.)).w_full().bg(theme::border())),
                MenuItem::Header(label) => div()
                    .h(px(ROW_HEIGHT))
                    .mx(px(PADDING))
                    .px_2()
                    .flex()
                    .items_center()
                    .text_color(theme::dim())
                    .whitespace_nowrap()
                    .child(label.clone()),
                MenuItem::Action {
                    label,
                    action,
                    disabled,
                    checked,
                } => self.row(
                    label.clone(),
                    shortcut_text(action.as_ref(), window),
                    check_column.then_some(checked.unwrap_or(false)),
                    false,
                    *disabled,
                    highlighted == Some(i),
                ),
                MenuItem::Submenu {
                    label, disabled, ..
                } => self.row(
                    label.clone(),
                    None,
                    check_column.then_some(false),
                    true,
                    *disabled,
                    highlighted == Some(i),
                ),
            };
            panel = panel.child(
                row.on_mouse_move(
                    cx.listener(move |this, _: &MouseMoveEvent, _, cx| this.hover(k, i, cx)),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseUpEvent, _, cx| this.activate(k, i, cx)),
                ),
            );
        }

        // Remember where this panel ends up, for placing its submenu; a
        // change means another frame, so a submenu that doesn't fit on the
        // right moves to the left at once.
        let drawn = self.drawn.clone();
        panel = panel.child(
            canvas(
                move |bounds, window, _| {
                    let mut drawn = drawn.borrow_mut();
                    if drawn.len() <= k {
                        drawn.resize(k + 1, None);
                    }
                    if drawn[k] != Some(bounds) {
                        drawn[k] = Some(bounds);
                        window.refresh();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );

        // The open submenu: beside its row (on the right, or on the left
        // where the right has no room), kept inside the window.
        if let Some(i) = highlighted
            && self.levels.len() > k + 1
        {
            let top: f32 = items[..i].iter().map(MenuItem::height).sum();
            let wrapper = div().absolute().top(px(top - BORDER));
            let submenu = anchored().snap_to_window_with_margin(px(EDGE));
            panel = panel.child(if self.submenu_on_left(k, window) {
                wrapper.left(px(0.)).child(
                    submenu
                        .anchor(Corner::TopRight)
                        .child(self.render_panel(k + 1, window, cx)),
                )
            } else {
                wrapper
                    .left(relative(1.))
                    .child(submenu.child(self.render_panel(k + 1, window, cx)))
            });
        }
        panel
    }

    /// Whether panel `k`'s submenu goes on its left: it doesn't fit on the
    /// right, and does on the left. Its width is the one it had last (or the
    /// minimum, the first time).
    fn submenu_on_left(&self, k: usize, window: &Window) -> bool {
        let drawn = self.drawn.borrow();
        let Some(parent) = drawn.get(k).copied().flatten() else {
            return false;
        };
        let width = drawn
            .get(k + 1)
            .copied()
            .flatten()
            .map_or(px(SUBMENU_MIN_WIDTH), |b| b.size.width);
        let room_right = window.viewport_size().width - px(EDGE) - parent.right();
        let room_left = parent.left() - px(EDGE);
        width > room_right && width <= room_left
    }

    fn row(
        &self,
        label: SharedString,
        shortcut: Option<String>,
        check: Option<bool>,
        submenu: bool,
        disabled: bool,
        highlighted: bool,
    ) -> gpui::Div {
        let color = if disabled {
            theme::dim()
        } else {
            theme::text()
        };
        div()
            .h(px(ROW_HEIGHT))
            .mx(px(PADDING))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .rounded_sm()
            .text_color(color)
            .when(highlighted, |d| d.bg(theme::selection()))
            .children(check.map(|c| div().w(px(14.)).flex_none().child(if c { "✓" } else { "" })))
            .child(div().flex_1().whitespace_nowrap().child(label))
            .children(shortcut.map(|s| div().flex_none().pl_4().text_color(theme::dim()).child(s)))
            .when(submenu, |d| {
                d.child(div().flex_none().pl_4().text_color(theme::dim()).child("▸"))
            })
    }
}

impl Render for PopupMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Menu")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.select_next(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.select_next(-1, cx)))
            .on_action(cx.listener(|this, _: &OpenSubmenu, _, cx| this.open_submenu(cx)))
            .on_action(cx.listener(|this, _: &CloseSubmenu, _, cx| {
                if !this.close_submenu(cx) {
                    cx.emit(MenuEvent::Neighbor(-1));
                }
            }))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.confirm(cx)))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                if !this.close_submenu(cx) {
                    cx.emit(MenuEvent::Dismiss);
                }
            }))
            .font_family(theme::font_family())
            .text_size(px(14.))
            .child(self.render_panel(0, window, cx))
    }
}

/// The shortcut bound to `action` for the main window, e.g. `Ctrl+W`. Looked up
/// in the `Workspace` context rather than via focus, which on a menu's first
/// frame isn't in the rendered dispatch tree yet.
fn shortcut_text(action: &dyn Action, window: &Window) -> Option<String> {
    let context = gpui::KeyContext::parse("Workspace").ok()?;
    let binding = window.highest_precedence_binding_for_action_in_context(action, context)?;
    let strokes: Vec<String> = binding
        .keystrokes()
        .iter()
        .map(|k| format_keystroke(k.modifiers(), k.key()))
        .collect();
    Some(strokes.join(" "))
}

fn format_keystroke(m: &gpui::Modifiers, key: &str) -> String {
    let mut out = String::new();
    if m.control {
        out.push_str("Ctrl+");
    }
    if m.alt {
        out.push_str(if cfg!(target_os = "macos") {
            "Opt+"
        } else {
            "Alt+"
        });
    }
    if m.shift {
        out.push_str("Shift+");
    }
    if m.platform {
        out.push_str(if cfg!(target_os = "macos") {
            "Cmd+"
        } else {
            "Super+"
        });
    }
    out.push_str(&key_name(key));
    out
}

fn key_name(key: &str) -> String {
    match key {
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        "escape" => "Esc".into(),
        "enter" => "Enter".into(),
        "space" => "Space".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Del".into(),
        k if k.len() > 1 && k.starts_with('f') && k[1..].bytes().all(|b| b.is_ascii_digit()) => {
            k.to_ascii_uppercase()
        }
        k => {
            let mut c = k.chars();
            match c.next() {
                Some(first) => first.to_uppercase().chain(c).collect(),
                None => String::new(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names() {
        let ctrl = gpui::Modifiers {
            control: true,
            ..Default::default()
        };
        assert_eq!(format_keystroke(&ctrl, "w"), "Ctrl+W");
        assert_eq!(format_keystroke(&Default::default(), "f11"), "F11");
        assert_eq!(format_keystroke(&ctrl, "pagedown"), "Ctrl+PgDn");
        assert_eq!(format_keystroke(&Default::default(), "home"), "Home");
    }
}
