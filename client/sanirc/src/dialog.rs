//! Modal dialogs (`docs/client/features/dialogs.md`): a title, a message,
//! optional text or password fields and buttons, over a dimmed backdrop.
//! One at a time; later ones wait in a queue.
//!
//! The [`DialogHost`] belongs to the workspace and is handed to whoever needs
//! to ask something. A dialog's handler gets the pressed button and the field
//! values and says what happens next: close, stay open with an error, or
//! wait for a background task (deriving a key from a password is slow on
//! purpose) that ends in one of those.

use std::collections::VecDeque;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, MouseButton,
    SharedString, Task, Window, div, hsla, prelude::*, px,
};

use crate::actions::{CloseSettings, FocusNextField, FocusPrevField, Submit};
use crate::form::{button, primary_button};
use crate::input::TextInput;
use crate::theme;

/// Work to do once a dialog has closed, e.g. opening the next one. Handlers
/// run while the host is busy, so they can't open dialogs themselves.
pub type Then = Box<dyn FnOnce(&mut Window, &mut App)>;

/// What a dialog's handler decides after a button press.
pub enum Outcome {
    Close,
    /// Close, then run this.
    CloseThen(Then),
    /// Stay open and show this message.
    Error(String),
    /// Disable the buttons until the task ends: `Ok` closes (and runs the
    /// follow-up, if any), `Err` shows the message and lets the user try again.
    Busy(Task<Result<Option<Then>, String>>),
}

/// Called with the pressed button's id and the field values (in order).
pub type Handler = Box<dyn FnMut(&'static str, &[String], &mut Window, &mut App) -> Outcome>;

struct Button {
    id: &'static str,
    label: SharedString,
    /// Pressed by Enter.
    default: bool,
    /// Pressed by Escape.
    cancel: bool,
    /// Drawn in the error colour; never the default.
    destructive: bool,
}

struct Field {
    label: SharedString,
    masked: bool,
}

/// What a dialog shows. Build with the methods, e.g.
/// `DialogSpec::new("Unlock", "…").password("Master password").default_button("ok", "Unlock")`.
pub struct DialogSpec {
    title: SharedString,
    message: SharedString,
    fields: Vec<Field>,
    buttons: Vec<Button>,
}

impl DialogSpec {
    pub fn new(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            fields: Vec::new(),
            buttons: Vec::new(),
        }
    }

    /// A masked field with a show/hide toggle.
    pub fn password(mut self, label: impl Into<SharedString>) -> Self {
        self.fields.push(Field {
            label: label.into(),
            masked: true,
        });
        self
    }

    fn push(mut self, id: &'static str, label: impl Into<SharedString>, flags: [bool; 3]) -> Self {
        let [default, cancel, destructive] = flags;
        self.buttons.push(Button {
            id,
            label: label.into(),
            default: default && !destructive,
            cancel,
            destructive,
        });
        self
    }

    /// The primary button, pressed by Enter.
    pub fn default_button(self, id: &'static str, label: impl Into<SharedString>) -> Self {
        self.push(id, label, [true, false, false])
    }

    /// Pressed by Escape.
    pub fn cancel_button(self, id: &'static str, label: impl Into<SharedString>) -> Self {
        self.push(id, label, [false, true, false])
    }

    /// Pressed by Enter and by Escape: the only button of a notice.
    pub fn ok_button(self, id: &'static str, label: impl Into<SharedString>) -> Self {
        self.push(id, label, [true, true, false])
    }

    /// Red, and only ever pressed by mouse.
    pub fn destructive_button(self, id: &'static str, label: impl Into<SharedString>) -> Self {
        self.push(id, label, [false, false, true])
    }
}

struct Open {
    spec: DialogSpec,
    handler: Handler,
    inputs: Vec<Entity<TextInput>>,
    /// Per field: the password is shown in clear.
    revealed: Vec<bool>,
    error: Option<String>,
    busy: Option<Task<()>>,
}

pub enum DialogEvent {
    /// The last dialog closed and there was no earlier focus to return to.
    Closed,
}

impl gpui::EventEmitter<DialogEvent> for DialogHost {}

pub struct DialogHost {
    focus_handle: FocusHandle,
    current: Option<Open>,
    queue: VecDeque<(DialogSpec, Handler)>,
    /// Where the focus was before the first dialog opened.
    restore_focus: Option<FocusHandle>,
}

impl DialogHost {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            current: None,
            queue: VecDeque::new(),
            restore_focus: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.current.is_some()
    }

    /// Show a dialog now, or after the ones already waiting.
    pub fn open(
        &mut self,
        spec: DialogSpec,
        handler: impl FnMut(&'static str, &[String], &mut Window, &mut App) -> Outcome + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.queue.push_back((spec, Box::new(handler)));
        if self.current.is_none() {
            self.restore_focus = window.focused(cx);
            self.show_next(window, cx);
        }
    }

    /// A message with an OK button.
    pub fn notice(
        &mut self,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec = DialogSpec::new(title, message).ok_button("ok", "OK");
        self.open(spec, |_, _, _, _| Outcome::Close, window, cx);
    }

    fn show_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((spec, handler)) = self.queue.pop_front() else {
            self.current = None;
            match self.restore_focus.take() {
                Some(focus) => window.focus(&focus),
                // Nothing had the focus (e.g. a dialog at start): the owner
                // decides where it goes.
                None => cx.emit(DialogEvent::Closed),
            }
            cx.notify();
            return;
        };
        let inputs: Vec<Entity<TextInput>> = spec
            .fields
            .iter()
            .map(|f| {
                cx.new(|cx| {
                    let mut t = TextInput::new("", cx).with_tab_stop();
                    t.set_masked(f.masked);
                    t
                })
            })
            .collect();
        match inputs.first() {
            Some(first) => window.focus(&first.focus_handle(cx)),
            None => window.focus(&self.focus_handle),
        }
        self.current = Some(Open {
            revealed: vec![false; spec.fields.len()],
            spec,
            handler,
            inputs,
            error: None,
            busy: None,
        });
        cx.notify();
    }

    fn press(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.current.as_mut() else {
            return;
        };
        if open.busy.is_some() {
            return;
        }
        let values: Vec<String> = open
            .inputs
            .iter()
            .map(|i| i.read(cx).text().to_string())
            .collect();
        match (open.handler)(id, &values, window, cx) {
            Outcome::Close => self.show_next(window, cx),
            Outcome::CloseThen(then) => {
                self.show_next(window, cx);
                window.defer(cx, then);
            }
            Outcome::Error(message) => {
                open.error = Some(message);
                cx.notify();
            }
            Outcome::Busy(task) => {
                open.error = None;
                open.busy = Some(cx.spawn_in(window, async move |this, cx| {
                    let result = task.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        let Some(open) = this.current.as_mut() else {
                            return;
                        };
                        open.busy = None;
                        match result {
                            Ok(then) => {
                                this.show_next(window, cx);
                                if let Some(then) = then {
                                    window.defer(cx, then);
                                }
                            }
                            Err(message) => {
                                open.error = Some(message);
                                cx.notify();
                            }
                        }
                    });
                }));
                cx.notify();
            }
        }
    }

    fn press_role(&mut self, cancel: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.current.as_ref().and_then(|o| {
            o.spec
                .buttons
                .iter()
                .find(|b| if cancel { b.cancel } else { b.default })
                .map(|b| b.id)
        });
        if let Some(id) = id {
            self.press(id, window, cx);
        }
    }

    fn toggle_reveal(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(open) = self.current.as_mut() else {
            return;
        };
        let (Some(shown), Some(input)) = (open.revealed.get_mut(index), open.inputs.get(index))
        else {
            return;
        };
        *shown = !*shown;
        let masked = !*shown;
        input.update(cx, |i, cx| {
            i.set_masked(masked);
            cx.notify();
        });
        cx.notify();
    }

    fn render_field(
        &self,
        open: &Open,
        index: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = &open.spec.fields[index];
        let input = open.inputs[index].clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_color(theme::dim()).child(field.label.clone()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py(px(3.))
                            .bg(theme::background())
                            .border_1()
                            .border_color(if focused {
                                theme::accent()
                            } else {
                                theme::border()
                            })
                            .rounded_sm()
                            .child(input),
                    )
                    .when(field.masked, |d| {
                        let label = if open.revealed[index] { "Hide" } else { "Show" };
                        d.child(
                            button(("dialog-reveal", index), label).on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| this.toggle_reveal(index, cx),
                            )),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Focusable for DialogHost {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DialogHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(open) = self.current.as_ref() else {
            return div().into_any_element();
        };
        let busy = open.busy.is_some();
        let fields: Vec<_> = (0..open.inputs.len())
            .map(|i| self.render_field(open, i, window, cx))
            .collect();
        let buttons: Vec<_> = open
            .spec
            .buttons
            .iter()
            .map(|b| {
                let id = b.id;
                let el = if b.default {
                    primary_button(
                        gpui::ElementId::Name(format!("dialog-button-{id}").into()),
                        b.label.clone(),
                    )
                } else if b.destructive {
                    button(
                        gpui::ElementId::Name(format!("dialog-button-{id}").into()),
                        b.label.clone(),
                    )
                    .bg(theme::error())
                    .border_color(theme::error())
                    .text_color(gpui::white())
                } else {
                    button(
                        gpui::ElementId::Name(format!("dialog-button-{id}").into()),
                        b.label.clone(),
                    )
                };
                if busy {
                    el.opacity(0.5).cursor_default()
                } else {
                    el.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.press(id, window, cx)
                    }))
                }
            })
            .collect();
        div()
            .id("dialog-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(hsla(0., 0., 0., 0.5))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("dialog")
                    .key_context("Dialog")
                    .track_focus(&self.focus_handle)
                    .on_action(cx.listener(|this, _: &Submit, window, cx| {
                        this.press_role(false, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &CloseSettings, window, cx| {
                        this.press_role(true, window, cx)
                    }))
                    .on_action(cx.listener(|_, _: &FocusNextField, window, _| window.focus_next()))
                    .on_action(cx.listener(|_, _: &FocusPrevField, window, _| window.focus_prev()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // A fixed width: with a relative one, wrapped text is
                    // measured as one line and the buttons spill out below.
                    .w(px(480.))
                    .flex_none()
                    .mx_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .bg(theme::panel())
                    .text_color(theme::text())
                    .border_1()
                    .border_color(theme::border())
                    .rounded_lg()
                    .shadow_lg()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(open.spec.title.clone()),
                    )
                    .children(
                        open.spec
                            .message
                            .split("\n\n")
                            .map(|p| div().w_full().child(SharedString::from(p.to_string()))),
                    )
                    .children(fields)
                    .children(
                        open.error
                            .clone()
                            .map(|e| div().text_color(theme::error()).child(e)),
                    )
                    .when(busy, |d| {
                        d.child(div().text_color(theme::dim()).child("Working…"))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .children(buttons),
                    ),
            )
            .into_any_element()
    }
}
