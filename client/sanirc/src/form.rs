//! Renders any form (a contract with its layout, see `sanirc-forms`) and edits
//! its draft. The owner decides what saving means.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Stateful,
    Subscription, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};
use sanirc_forms::{
    Draft, FieldDef, FieldError, FieldItem, FieldType, Fieldset, Form, Item, RepeatItem,
    SecretEdit, Value, Widget,
};

use crate::actions::SetOption;
use crate::input::{InputEvent, TextInput};
use crate::menu::{MenuEvent, MenuItem, PopupMenu};
use crate::theme;

pub enum FormEvent {
    /// The draft changed.
    Changed,
}

impl EventEmitter<FormEvent> for FormView {}

/// A field, or one cell of a list<record> field.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    field: String,
    cell: Option<(usize, String)>,
}

impl Key {
    fn field(field: &str) -> Self {
        Self {
            field: field.to_string(),
            cell: None,
        }
    }

    fn cell(field: &str, row: usize, column: &str) -> Self {
        Self {
            field: field.to_string(),
            cell: Some((row, column.to_string())),
        }
    }

    fn id(&self, what: &str) -> ElementId {
        let name = match &self.cell {
            None => format!("{what}:{}", self.field),
            Some((row, col)) => format!("{what}:{}:{row}:{col}", self.field),
        };
        ElementId::Name(name.into())
    }
}

struct OpenSelect {
    field: String,
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    _events: Subscription,
}

pub struct FormView {
    form: Rc<Form>,
    draft: Draft,
    focus_handle: FocusHandle,
    /// One input per text field or cell, created when first rendered.
    inputs: HashMap<Key, (Entity<TextInput>, Subscription)>,
    /// The first input in render order, for initial focus.
    first_input: Option<Entity<TextInput>>,
    /// Whether each secret field had a stored value when the form opened.
    secret_stored: HashMap<String, bool>,
    /// Secret fields the user asked to clear.
    cleared: HashSet<String>,
    /// Problems only the owner can know about (e.g. a duplicate name).
    extra_errors: HashMap<String, String>,
    /// Fields the user changed: their errors show while typing. Everything
    /// else waits for a save attempt.
    touched: HashSet<String>,
    show_all_errors: bool,
    select: Option<OpenSelect>,
    /// Where each dropdown box was painted, to open its menu right below it.
    select_boxes: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// The shown page (tab) of a form with several pages.
    page: usize,
    /// The password store is locked: secret fields can't tell whether
    /// anything is stored.
    secrets_locked: bool,
}

impl FormView {
    pub fn new(form: Rc<Form>, draft: Draft, cx: &mut Context<Self>) -> Self {
        let secret_stored = draft
            .values()
            .iter()
            .filter_map(|(name, v)| match v {
                Value::Secret(SecretEdit::Unchanged { stored }) => Some((name.clone(), *stored)),
                _ => None,
            })
            .collect();
        Self {
            form,
            draft,
            focus_handle: cx.focus_handle(),
            inputs: HashMap::new(),
            first_input: None,
            secret_stored,
            cleared: HashSet::new(),
            extra_errors: HashMap::new(),
            touched: HashSet::new(),
            show_all_errors: false,
            select: None,
            select_boxes: Rc::default(),
            secrets_locked: false,
            page: 0,
        }
    }

    pub fn draft(&self) -> &Draft {
        &self.draft
    }

    pub fn form(&self) -> &Form {
        &self.form
    }

    pub fn is_dirty(&self) -> bool {
        self.draft.is_dirty()
    }

    /// Everything that keeps the draft from being saved.
    pub fn errors(&self) -> Vec<FieldError> {
        let mut errors = self.form.errors(&self.draft);
        errors.extend(self.extra_errors.iter().map(|(field, message)| FieldError {
            field: field.clone(),
            row: None,
            column: None,
            message: message.clone(),
        }));
        errors
    }

    /// Show every error, not just those of fields the user touched, and go to
    /// the first page with one unless the current page has one.
    pub fn show_errors(&mut self, cx: &mut Context<Self>) {
        self.show_all_errors = true;
        let errors = self.errors();
        let has_error = |page: &sanirc_forms::Page| {
            page.fields()
                .iter()
                .any(|f| errors.iter().any(|e| e.field == *f))
        };
        let pages = &self.form.layout.pages;
        if !pages.get(self.page).is_some_and(has_error)
            && let Some(first) = pages.iter().position(has_error)
        {
            self.page = first;
        }
        cx.notify();
    }

    /// Secret fields say "locked" instead of "not set".
    pub fn set_secrets_locked(&mut self, locked: bool) {
        self.secrets_locked = locked;
    }

    /// The shown page (tab).
    pub fn page(&self) -> usize {
        self.page
    }

    /// Switch to page `index` and focus its first field once it is shown.
    pub fn show_page(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.form.layout.pages.len() || index == self.page {
            return;
        }
        self.page = index;
        self.first_input = None;
        cx.on_next_frame(window, |this, window, cx| {
            let handle = this.initial_focus(cx);
            window.focus(&handle);
        });
        cx.notify();
    }

    /// Next (`1`) or previous (`-1`) page, wrapping around.
    pub fn cycle_page(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.form.layout.pages.len() as isize;
        if n > 1 {
            let next = (self.page as isize + delta).rem_euclid(n) as usize;
            self.show_page(next, window, cx);
        }
    }

    pub fn set_extra_error(
        &mut self,
        field: &str,
        message: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match message {
            Some(m) => self.extra_errors.insert(field.to_string(), m),
            None => self.extra_errors.remove(field),
        };
        cx.notify();
    }

    /// Back to the values the form started with.
    pub fn revert(&mut self, cx: &mut Context<Self>) {
        self.draft.revert();
        self.inputs.clear();
        self.first_input = None;
        self.cleared.clear();
        self.touched.clear();
        self.extra_errors.clear();
        self.show_all_errors = false;
        cx.emit(FormEvent::Changed);
        cx.notify();
    }

    /// What to focus when the form opens: its first text field (known once
    /// the form has been rendered).
    pub fn initial_focus(&self, cx: &App) -> FocusHandle {
        match &self.first_input {
            Some(input) => input.focus_handle(cx),
            None => self.focus_handle.clone(),
        }
    }

    // ------------------------------------------------------------ values

    fn value(&self, key: &Key) -> &Value {
        match &key.cell {
            None => self.draft.get(&key.field),
            Some((row, col)) => self.draft.cell(&key.field, *row, col),
        }
    }

    fn set_value(&mut self, key: &Key, value: Value, cx: &mut Context<Self>) {
        match &key.cell {
            None => self.draft.set(&key.field, value),
            Some((row, col)) => self.draft.set_cell(&key.field, *row, col, value),
        }
        self.changed(&key.field, cx);
    }

    fn changed(&mut self, field: &str, cx: &mut Context<Self>) {
        self.touched.insert(field.to_string());
        cx.emit(FormEvent::Changed);
        cx.notify();
    }

    /// The contract definition of a field or cell.
    fn def<'a>(form: &'a Form, key: &Key) -> Option<&'a FieldDef> {
        let def = form.contract.field(&key.field)?;
        match &key.cell {
            None => Some(def),
            Some((_, col)) => def.record_fields()?.iter().find(|f| f.name == col),
        }
    }

    fn text_changed(&mut self, key: &Key, text: String, cx: &mut Context<Self>) {
        let form = self.form.clone();
        let Some(def) = Self::def(&form, key) else {
            return;
        };
        let value = match &def.ty {
            FieldType::Int { .. } => match text.trim() {
                "" => Value::Empty,
                t => t.parse().map(Value::Int).unwrap_or(Value::Str(text)),
            },
            FieldType::StringList => Value::List(
                text.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
            ),
            FieldType::Secret => Value::Secret(if !text.is_empty() {
                SecretEdit::Set(text)
            } else if self.cleared.contains(&key.field) {
                SecretEdit::Clear
            } else {
                SecretEdit::Unchanged {
                    stored: self.secret_stored.get(&key.field).copied().unwrap_or(false),
                }
            }),
            _ => Value::Str(text),
        };
        self.set_value(key, value, cx);
    }

    /// Rows were added, removed or moved: cell inputs are keyed by row, so
    /// they are rebuilt from the draft.
    fn rows_changed(&mut self, field: &str, cx: &mut Context<Self>) {
        self.inputs
            .retain(|k, _| !(k.field == field && k.cell.is_some()));
        self.changed(field, cx);
    }

    fn clear_secret(&mut self, field: &str, cx: &mut Context<Self>) {
        self.cleared.insert(field.to_string());
        if let Some((input, _)) = self.inputs.get(&Key::field(field)) {
            input.update(cx, |i, cx| i.set_text("", cx));
        }
        self.set_value(&Key::field(field), Value::Secret(SecretEdit::Clear), cx);
    }

    // ------------------------------------------------------------ select

    /// Open a dropdown's menu right below its box (at `fallback` if the box
    /// hasn't been painted), as wide as the box, the current choice highlighted.
    fn open_select(
        &mut self,
        field: &str,
        fallback: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(options) = self
            .form
            .contract
            .field(field)
            .and_then(|d| d.ty.enum_options())
        else {
            return;
        };
        let current = self.draft.get(field).as_str();
        let items = options
            .iter()
            .map(|o| {
                let action = SetOption {
                    field: field.to_string(),
                    value: o.value.to_string(),
                };
                MenuItem::action(o.label, action).checked(o.value == current)
            })
            .collect();
        let selected = options.iter().position(|o| o.value == current);
        let bounds = self.select_boxes.borrow().get(field).copied();
        let position = bounds.map_or(fallback, |b| b.bottom_left() + point(px(0.), px(2.)));
        let width = bounds.map_or(px(0.), |b| b.size.width);
        let menu = cx.new(|cx| {
            let menu = PopupMenu::new(items, cx).with_min_width(width);
            match selected {
                Some(i) => menu.with_highlighted(i),
                None => menu,
            }
        });
        let events = cx.subscribe_in(&menu, window, |this, _, ev: &MenuEvent, window, cx| {
            if let MenuEvent::Activate(action) = ev
                && let Some(set) = action.as_ref().as_any().downcast_ref::<SetOption>()
            {
                let key = Key::field(&set.field);
                this.set_value(&key, Value::str(&set.value), cx);
            }
            this.close_select(window, cx);
        });
        window.focus(&menu.focus_handle(cx));
        self.select = Some(OpenSelect {
            field: field.to_string(),
            menu,
            position,
            _events: events,
        });
        cx.notify();
    }

    fn close_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.select.take().is_some() {
            window.focus(&self.focus_handle);
            cx.notify();
        }
    }

    /// The open dropdown over a backdrop that closes it on outside clicks.
    fn render_select(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.select.as_ref()?;
        let size = window.viewport_size();
        Some(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("select-backdrop")
                        .w(size.width)
                        .h(size.height)
                        .occlude()
                        .on_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, window, cx| {
                            this.close_select(window, cx)
                        }))
                        .child(
                            anchored()
                                .position(open.position)
                                .snap_to_window_with_margin(px(4.))
                                .child(open.menu.clone()),
                        ),
                ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    // ------------------------------------------------------------ inputs

    fn input(
        &mut self,
        key: Key,
        initial: String,
        placeholder: SharedString,
        masked: bool,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let input = match self.inputs.get(&key) {
            Some((input, _)) => {
                if input.read(cx).placeholder() != &placeholder {
                    input.update(cx, |i, cx| i.set_placeholder(placeholder, cx));
                }
                input.clone()
            }
            None => {
                let input = cx.new(|cx| {
                    let mut t = TextInput::new(placeholder, cx).with_tab_stop();
                    t.set_masked(masked);
                    t.set_text(initial, cx);
                    t
                });
                let k = key.clone();
                let events = cx.subscribe(&input, move |this, input, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Changed) {
                        let text = input.read(cx).text().to_string();
                        this.text_changed(&k, text, cx);
                    }
                });
                self.inputs.insert(key, (input.clone(), events));
                input
            }
        };
        if self.first_input.is_none() {
            self.first_input = Some(input.clone());
        }
        input
    }

    fn input_box(
        &self,
        input: Entity<TextInput>,
        width: Option<Pixels>,
        has_error: bool,
        window: &Window,
        cx: &App,
    ) -> Div {
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        let border = if has_error {
            theme::error()
        } else if focused {
            theme::accent()
        } else {
            theme::border()
        };
        div()
            .px_2()
            .py(px(3.))
            .bg(theme::background())
            .border_1()
            .border_color(border)
            .rounded_sm()
            // Without a width the box takes the full width of its field by
            // stretching. An explicit 100% instead didn't always resolve
            // inside the field's flex column, and the box collapsed.
            .map(|d| match width {
                Some(w) => d.w(w).flex_none(),
                None => d.min_w_0(),
            })
            .child(input)
    }

    // ------------------------------------------------------------ render

    fn shown(&self, item: &FieldItem) -> bool {
        !item.hidden
            && self.form.contract.field(&item.field).is_some()
            && item.visible_if.as_ref().is_none_or(|c| c.eval(&self.draft))
    }

    fn fieldset(
        &mut self,
        set: &Fieldset,
        errors: &[FieldError],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = div().flex().flex_col().gap(px(12.));
        let mut grid: Vec<AnyElement> = Vec::new();
        let columns = set.columns as usize;
        for item in &set.items {
            match item {
                Item::Field(f) => {
                    if self.shown(f) {
                        grid.push(self.field(f, errors, window, cx));
                    }
                }
                Item::Row(fields) => {
                    let shown: Vec<&FieldItem> = fields.iter().filter(|f| self.shown(f)).collect();
                    if !shown.is_empty() {
                        body = flush(body, &mut grid, columns);
                        let cells: Vec<AnyElement> = shown
                            .into_iter()
                            .map(|f| self.field(f, errors, window, cx))
                            .collect();
                        body = body.child(grid_row(cells, 0));
                    }
                }
                Item::Repeat(r) => {
                    if r.visible_if.as_ref().is_none_or(|c| c.eval(&self.draft)) {
                        body = flush(body, &mut grid, columns);
                        body = body.child(self.repeat(r, errors, window, cx));
                    }
                }
                Item::Note(text) => {
                    body = flush(body, &mut grid, columns);
                    body = body.child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::dim())
                            .child(text.clone()),
                    );
                }
                Item::Action(a) => {
                    // No form uses actions yet; shown so a layout can place one.
                    body = flush(body, &mut grid, columns);
                    let label = a.label.clone().unwrap_or_else(|| a.action.clone());
                    body = body.child(
                        button(ElementId::Name(a.action.clone().into()), label).opacity(0.5),
                    );
                }
            }
        }
        body = flush(body, &mut grid, columns);
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(set.label.clone().map(|label| {
                div()
                    .pb_1()
                    .border_b_1()
                    .border_color(theme::border())
                    .text_color(theme::text())
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(label)
            }))
            .child(body)
            .into_any_element()
    }

    fn field(
        &mut self,
        item: &FieldItem,
        errors: &[FieldError],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let form = self.form.clone();
        let Some(def) = form.contract.field(&item.field) else {
            return div().into_any_element();
        };
        let key = Key::field(&item.field);
        let label = item.label.clone().unwrap_or_else(|| def.name.to_string());
        let help = item
            .help
            .clone()
            .or_else(|| (!def.description.is_empty()).then(|| def.description.to_string()));
        let error = errors
            .iter()
            .find(|e| e.field == item.field && e.row.is_none())
            .map(|e| e.message.clone());
        let width = item.width.map(chars_to_px);
        let placeholder: SharedString = item.placeholder.clone().unwrap_or_default().into();

        let control = match item.widget_for(&def.ty).unwrap_or(Widget::Text) {
            Widget::Checkbox | Widget::Toggle => {
                return div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(self.checkbox(&key, Some(label), cx))
                    .children(help.map(help_text))
                    .children(error.map(error_text))
                    .into_any_element();
            }
            Widget::Select => self.select_button(&key, def, error.is_some(), cx),
            Widget::Radio => self.radio(&key, def, cx),
            Widget::Password => self.password(&key, width, error.is_some(), window, cx),
            _ => {
                let text = text_of(self.value(&key));
                let input = self.input(key, text, placeholder, false, cx);
                self.input_box(input, width, error.is_some(), window, cx)
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(field_label(label))
            .child(control)
            .children(help.map(help_text))
            .children(error.map(error_text))
            .into_any_element()
    }

    fn checkbox(&mut self, key: &Key, label: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let checked = self.value(key).as_bool();
        let k = key.clone();
        div()
            .id(key.id("check"))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .child(check_box(checked))
            .children(label)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let v = !this.value(&k).as_bool();
                this.set_value(&k, Value::Bool(v), cx);
            }))
            .into_any_element()
    }

    fn select_button(
        &mut self,
        key: &Key,
        def: &FieldDef,
        has_error: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.value(key).as_str().to_string();
        let label = def
            .ty
            .enum_options()
            .and_then(|o| o.iter().find(|o| o.value == current))
            .map_or(current.clone(), |o| o.label.to_string());
        let field = key.field.clone();
        let boxes = self.select_boxes.clone();
        let painted = key.field.clone();
        let open = self.select.as_ref().is_some_and(|s| s.field == key.field);
        div()
            .id(key.id("select"))
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py(px(3.))
            .w_full()
            .max_w(px(360.))
            .bg(theme::background())
            .border_1()
            .border_color(if has_error {
                theme::error()
            } else if open {
                theme::accent()
            } else {
                theme::border()
            })
            .rounded_sm()
            .cursor_pointer()
            .hover(|s| s.border_color(theme::accent()))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(div().flex_none().text_color(theme::dim()).child("▾"))
            .child(
                canvas(
                    move |bounds, _, _| {
                        boxes.borrow_mut().insert(painted.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_select(&field, ev.position, window, cx);
                }),
            )
            .into_any_element()
    }

    fn radio(&mut self, key: &Key, def: &FieldDef, cx: &mut Context<Self>) -> AnyElement {
        let current = self.value(key).as_str().to_string();
        let options = def.ty.enum_options().unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(options.iter().map(|o| {
                let k = key.clone();
                let value = o.value;
                div()
                    .id(key.id(&format!("radio-{value}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .child(radio_dot(o.value == current))
                    .child(o.label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_value(&k, Value::str(value), cx);
                    }))
            }))
            .into_any_element()
    }

    fn password(
        &mut self,
        key: &Key,
        width: Option<Pixels>,
        has_error: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let edit = self
            .value(key)
            .as_secret()
            .cloned()
            .unwrap_or(SecretEdit::Unchanged { stored: false });
        let placeholder = match &edit {
            SecretEdit::Unchanged { stored: true } => "•••••••• stored; type to replace",
            SecretEdit::Clear => "removed when you save",
            SecretEdit::Unchanged { stored: false } if self.secrets_locked => {
                "locked; type to replace"
            }
            _ => "not set",
        };
        let can_clear = matches!(
            edit,
            SecretEdit::Unchanged { stored: true } | SecretEdit::Set(_)
        );
        let input = self.input(key.clone(), String::new(), placeholder.into(), true, cx);
        let field = key.field.clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(self.input_box(input, width, has_error, window, cx).flex_1())
            .when(can_clear, |d| {
                d.child(button(key.id("clear"), "Clear").on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.clear_secret(&field, cx)),
                ))
            })
            .into_any_element()
    }

    fn repeat(
        &mut self,
        r: &RepeatItem,
        errors: &[FieldError],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let form = self.form.clone();
        let Some(def) = form.contract.field(&r.field) else {
            return div().into_any_element();
        };
        let Some(record) = def.record_fields() else {
            return div().into_any_element();
        };
        let rows = self.draft.get(&r.field).as_records().len();
        let columns: Vec<(&FieldItem, &FieldDef)> = r
            .columns
            .iter()
            .filter(|c| !c.hidden)
            .filter_map(|c| record.iter().find(|f| f.name == c.field).map(|d| (c, d)))
            .collect();
        let is_check = |d: &FieldDef| matches!(d.ty, FieldType::Bool);
        let width = |c: &FieldItem, d: &FieldDef| {
            c.width
                .map(chars_to_px)
                .or_else(|| is_check(d).then_some(px(40.)))
        };
        let can_remove = rows > r.min.unwrap_or(0);
        let can_add = r.max.is_none_or(|max| rows < max);

        let mut list = div().flex().flex_col().gap(px(6.));
        if rows > 0 {
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(theme::text())
                    .children(columns.iter().map(|(c, d)| {
                        cell(width(c, d)).child(c.label.clone().unwrap_or_else(|| c.field.clone()))
                    }))
                    .child(div().w(px(ROW_BUTTONS_WIDTH)).flex_none()),
            );
        }
        for row in 0..rows {
            let mut line = div().flex().flex_row().items_center().gap(px(8.));
            for (c, d) in &columns {
                let key = Key::cell(&r.field, row, &c.field);
                let has_error = errors.iter().any(|e| {
                    e.field == r.field
                        && e.row == Some(row)
                        && e.column.as_deref() == Some(&c.field)
                });
                let content = if is_check(d) {
                    self.checkbox(&key, None, cx)
                } else {
                    let text = text_of(self.value(&key));
                    let placeholder = c.placeholder.clone().unwrap_or_default().into();
                    let input = self.input(key, text, placeholder, false, cx);
                    self.input_box(input, None, has_error, window, cx)
                        .into_any_element()
                };
                line = line.child(cell(width(c, d)).child(content));
            }
            let field = r.field.clone();
            let buttons = div()
                .w(px(ROW_BUTTONS_WIDTH))
                .flex_none()
                .flex()
                .flex_row()
                .gap_1()
                .child(self.row_button(&field, row, "↑", row > 0, RowOp::Up, cx))
                .child(self.row_button(&field, row, "↓", row + 1 < rows, RowOp::Down, cx))
                .child(self.row_button(&field, row, "✕", can_remove, RowOp::Remove, cx));
            list = list.child(line.child(buttons));
            for e in errors
                .iter()
                .filter(|e| e.field == r.field && e.row == Some(row))
            {
                let column = e
                    .column
                    .as_deref()
                    .and_then(|c| columns.iter().find(|(item, _)| item.field == c))
                    .and_then(|(item, _)| item.label.clone())
                    .unwrap_or_default();
                list = list.child(error_text(format!("{column}: {}", e.message)));
            }
        }

        let field = r.field.clone();
        let add_label = format!("+ {}", r.add_label.as_deref().unwrap_or("Add"));
        let mut add = button(Key::field(&r.field).id("add"), add_label);
        add = if can_add {
            add.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let form = this.form.clone();
                if let Some(def) = form.contract.field(&field) {
                    this.draft.add_record(def);
                    this.rows_changed(&field, cx);
                }
            }))
        } else {
            add.opacity(0.4)
        };
        let error = errors
            .iter()
            .find(|e| e.field == r.field && e.row.is_none())
            .map(|e| e.message.clone());

        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(r.label.clone().map(field_label))
            .child(list)
            .child(div().flex().flex_row().child(add))
            .children(r.help.clone().map(help_text))
            .children(error.map(error_text))
            .into_any_element()
    }

    fn row_button(
        &self,
        field: &str,
        row: usize,
        label: &'static str,
        enabled: bool,
        op: RowOp,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = Key::cell(field, row, label).id("row");
        let b = button(id, label).w(px(26.)).flex().justify_center();
        if !enabled {
            return b.opacity(0.3);
        }
        let field = field.to_string();
        b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            match op {
                RowOp::Up => this.draft.move_record(&field, row, -1),
                RowOp::Down => this.draft.move_record(&field, row, 1),
                RowOp::Remove => this.draft.remove_record(&field, row),
            }
            this.rows_changed(&field, cx);
        }))
    }
}

#[derive(Clone, Copy)]
enum RowOp {
    Up,
    Down,
    Remove,
}

const ROW_BUTTONS_WIDTH: f32 = 90.;

impl Focusable for FormView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FormView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = self.form.clone();
        self.first_input = None;
        let errors: Vec<FieldError> = self
            .errors()
            .into_iter()
            .filter(|e| self.show_all_errors || self.touched.contains(&e.field))
            .collect();
        let pages = &form.layout.pages;
        let current = self.page.min(pages.len().saturating_sub(1));

        // Several pages: tabs, with a marker on those holding an error.
        let tabs = (pages.len() > 1).then(|| {
            div()
                .flex()
                .flex_row()
                .flex_none()
                .gap_1()
                .px_6()
                .border_b_1()
                .border_color(theme::border())
                .children(pages.iter().enumerate().map(|(i, page)| {
                    let title = page
                        .title
                        .clone()
                        .unwrap_or_else(|| format!("Page {}", i + 1));
                    let fields = page.fields();
                    let has_error = errors.iter().any(|e| fields.contains(&e.field.as_str()));
                    let selected = i == current;
                    div()
                        .id(("form-tab", i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px_3()
                        .py(px(6.))
                        .border_b_2()
                        .cursor_pointer()
                        .map(|d| {
                            if selected {
                                d.border_color(theme::accent()).text_color(theme::text())
                            } else {
                                d.border_color(gpui::transparent_black())
                                    .text_color(theme::dim())
                                    .hover(|s| s.text_color(theme::text()))
                            }
                        })
                        .child(title)
                        .when(has_error, |d| {
                            d.child(div().text_color(theme::error()).child("●"))
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.show_page(i, window, cx)
                        }))
                }))
        });

        let mut body = div().flex().flex_col().gap(px(22.)).px_6().py_4();
        if let Some(page) = pages.get(current) {
            for set in &page.fieldsets {
                body = body.child(self.fieldset(set, &errors, window, cx));
            }
        }
        div()
            .id("form")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .children(tabs)
            .child(
                div()
                    .id("form-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .children(self.render_select(window, cx))
    }
}

// --------------------------------------------------------------- helpers

/// A button in the settings style.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px_2()
        .py(px(2.))
        .rounded_sm()
        .border_1()
        .border_color(theme::border())
        .cursor_pointer()
        .hover(|s| s.bg(theme::selection()))
        .child(label.into())
}

/// The highlighted button of a group (e.g. Save).
pub fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    button(id, label)
        .bg(theme::accent())
        .border_color(theme::accent())
        .text_color(gpui::white())
}

fn check_box(checked: bool) -> Div {
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .text_size(px(11.))
        .map(|d| {
            if checked {
                d.bg(theme::accent())
                    .border_color(theme::accent())
                    .text_color(gpui::white())
                    .child("✓")
            } else {
                d.bg(theme::background()).border_color(theme::dim())
            }
        })
}

/// The label above a field (or a table column): readable, unlike the dimmed
/// help text under it.
fn field_label(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme::text())
        .child(text.into())
}

/// A radio button: the shape of [`check_box`], round, with a dot when set.
fn radio_dot(selected: bool) -> Div {
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .map(|d| {
            if selected {
                d.border_color(theme::accent())
                    .bg(theme::accent())
                    .child(div().size(px(6.)).rounded_full().bg(gpui::white()))
            } else {
                d.bg(theme::background()).border_color(theme::dim())
            }
        })
}

fn help_text(text: String) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme::dim())
        .child(text)
}

fn error_text(text: String) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme::error())
        .child(text)
}

/// A table cell: fixed width, or a share of the rest. A flex column, so an
/// input box in it stretches to the cell's width like it does in a field; as
/// a plain block the box sometimes kept its content width and collapsed.
fn cell(width: Option<Pixels>) -> Div {
    let cell = div().flex().flex_col();
    match width {
        Some(w) => cell.w(w).flex_none(),
        None => cell.flex_1().min_w_0(),
    }
}

/// Approximate width of `n` characters of the UI font, plus padding.
fn chars_to_px(n: u32) -> Pixels {
    px(n as f32 * 8. + 20.)
}

/// What a text input shows for a value.
fn text_of(value: &Value) -> String {
    match value {
        Value::Str(s) => s.clone(),
        Value::Int(n) => n.to_string(),
        Value::List(items) => items.join(", "),
        _ => String::new(),
    }
}

/// Elements side by side, sharing the width; `pad_to` adds empty cells so a
/// short last row keeps the grid's column widths.
fn grid_row(cells: Vec<AnyElement>, pad_to: usize) -> Div {
    let n = cells.len();
    div()
        .flex()
        .flex_row()
        .gap(px(16.))
        .children(cells.into_iter().map(|c| div().flex_1().min_w_0().child(c)))
        .children((n..pad_to).map(|_| div().flex_1()))
}

/// Lay out the collected fields in rows of `columns`.
fn flush(mut body: Div, grid: &mut Vec<AnyElement>, columns: usize) -> Div {
    let columns = columns.max(1);
    let mut cells = std::mem::take(grid).into_iter().peekable();
    while cells.peek().is_some() {
        let row: Vec<AnyElement> = cells.by_ref().take(columns).collect();
        body = body.child(grid_row(row, columns));
    }
    body
}
