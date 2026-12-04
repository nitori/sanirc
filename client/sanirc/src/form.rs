//! Renders any form (a contract with its layout, see `sanirc-forms`) and edits
//! its draft. The owner decides what saving means.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Subscription,
    Window, anchored, canvas, deferred, div, point, prelude::*, px,
};
use sanirc_forms::{
    Draft, FieldDef, FieldError, FieldItem, FieldType, Fieldset, Form, Item, RepeatItem,
    SecretEdit, Value, Widget,
};

use crate::actions::SetOption;
use crate::input::{InputEvent, TextInput};
use crate::menu::{MenuEvent, MenuItem, PopupMenu};
use crate::theme;
use crate::ui::{self, INLINE, TIGHT};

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
                MenuItem::action(o.label.to_string(), action).checked(o.value == current)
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
        // Without a width the box takes the full width of its field by
        // stretching. An explicit 100% instead didn't always resolve inside
        // the field's flex column, and the box collapsed.
        ui::text_box(input, focused, has_error).when_some(width, |d, w| d.w(w).flex_none())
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
        let mut items: Vec<AnyElement> = Vec::new();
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
                        flush(&mut items, &mut grid, columns);
                        let cells: Vec<AnyElement> = shown
                            .into_iter()
                            .map(|f| self.field(f, errors, window, cx))
                            .collect();
                        items.push(ui::grid_row(cells, 0).into_any_element());
                    }
                }
                Item::Repeat(r) => {
                    if r.visible_if.as_ref().is_none_or(|c| c.eval(&self.draft)) {
                        flush(&mut items, &mut grid, columns);
                        items.push(self.repeat(r, errors, window, cx));
                    }
                }
                Item::Note(text) => {
                    flush(&mut items, &mut grid, columns);
                    items.push(ui::note(text.clone()).into_any_element());
                }
                Item::Action(a) => {
                    // No form uses actions yet; shown so a layout can place one.
                    flush(&mut items, &mut grid, columns);
                    let label = a.label.clone().unwrap_or_else(|| a.action.clone());
                    let id = ElementId::Name(a.action.clone().into());
                    items.push(
                        div()
                            .flex()
                            .child(ui::button(id, label).disabled(true))
                            .into_any_element(),
                    );
                }
            }
        }
        flush(&mut items, &mut grid, columns);
        ui::fieldset(set.label.clone().map(Into::into))
            .children(items)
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
                return ui::check_field(self.checkbox(&key, Some(label), cx))
                    .help(help)
                    .error(error)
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
        ui::field(Some(label.into()), control)
            .help(help)
            .error(error)
            .into_any_element()
    }

    fn checkbox(&mut self, key: &Key, label: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let checked = self.value(key).as_bool();
        let k = key.clone();
        ui::choice(
            key.id("check"),
            ui::checkbox(checked),
            label.map(Into::into),
        )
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
        ui::control_frame(open, has_error)
            .id(key.id("select"))
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(INLINE)
            .w_full()
            .max_w(ui::MAX_CONTROL_WIDTH)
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
        ui::radio_group(options.iter().map(|o| {
            let k = key.clone();
            let value = o.value.to_string();
            let id = key.id(&format!("radio-{value}"));
            ui::choice(
                id,
                ui::radio(o.value == current),
                Some(o.label.to_string().into()),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_value(&k, Value::str(&value), cx);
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
            .gap(INLINE)
            .child(self.input_box(input, width, has_error, window, cx).flex_1())
            .when(can_clear, |d| {
                d.child(ui::button(key.id("clear"), "Clear").on_click(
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

        let header = (rows > 0).then(|| {
            div()
                .flex()
                .flex_row()
                .gap(INLINE)
                .pb(TIGHT)
                .text_size(ui::TEXT_SMALL)
                .children(columns.iter().map(|(c, d)| {
                    cell(width(c, d)).child(c.label.clone().unwrap_or_else(|| c.field.clone()))
                }))
                .child(div().w(ROW_BUTTONS_WIDTH).flex_none())
        });
        let mut list = div().flex().flex_col().gap(INLINE);
        for row in 0..rows {
            let mut line = div().flex().flex_row().items_center().gap(INLINE);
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
                .w(ROW_BUTTONS_WIDTH)
                .flex_none()
                .flex()
                .flex_row()
                .gap(TIGHT)
                .child(self.row_button(&field, row, "↑", row > 0, RowOp::Up, cx))
                .child(self.row_button(&field, row, "↓", row + 1 < rows, RowOp::Down, cx))
                .child(self.row_button(&field, row, "✕", can_remove, RowOp::Remove, cx));
            let row_errors = errors
                .iter()
                .filter(|e| e.field == r.field && e.row == Some(row))
                .map(|e| {
                    let column = e
                        .column
                        .as_deref()
                        .and_then(|c| columns.iter().find(|(item, _)| item.field == c))
                        .and_then(|(item, _)| item.label.clone())
                        .unwrap_or_default();
                    ui::error_text(format!("{column}: {}", e.message))
                });
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(TIGHT)
                    .child(line.child(buttons))
                    .children(row_errors),
            );
        }

        let field = r.field.clone();
        let add_label = format!("+ {}", r.add_label.as_deref().unwrap_or("Add"));
        let add = ui::button(Key::field(&r.field).id("add"), add_label)
            .disabled(!can_add)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let form = this.form.clone();
                if let Some(def) = form.contract.field(&field) {
                    this.draft.add_record(def);
                    this.rows_changed(&field, cx);
                }
            }));
        let error = errors
            .iter()
            .find(|e| e.field == r.field && e.row.is_none())
            .map(|e| e.message.clone());

        let table = div().flex().flex_col().children(header).child(list).child(
            div()
                .flex()
                .flex_row()
                .when(rows > 0, |d| d.pt(INLINE))
                .child(add),
        );
        ui::field(r.label.clone().map(Into::into), table)
            .help(r.help.clone())
            .error(error)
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
    ) -> ui::Button {
        let id = Key::cell(field, row, label).id("row");
        let field = field.to_string();
        ui::button(id, label)
            .square()
            .disabled(!enabled)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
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

/// The ↑ ↓ ✕ buttons at the end of a table row.
const ROW_BUTTONS_WIDTH: Pixels = px(3. * 26. + 2. * 4.);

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
                .gap(TIGHT)
                .px(ui::PAGE_X)
                .border_b_1()
                .border_color(theme::border())
                .children(pages.iter().enumerate().map(|(i, page)| {
                    let title = page
                        .title
                        .clone()
                        .unwrap_or_else(|| format!("Page {}", i + 1));
                    let fields = page.fields();
                    let has_error = errors.iter().any(|e| fields.contains(&e.field.as_str()));
                    ui::tab(("form-tab", i), title, i == current, has_error).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| this.show_page(i, window, cx),
                    ))
                }))
        });

        let mut body = div()
            .flex()
            .flex_col()
            .gap(ui::SECTION)
            // No maximum width: with one, the layout measured the texts
            // inside at their unwrapped width and kept that, so they ran out
            // of the panel. The settings panel's own width limits it.
            .px(ui::PAGE_X)
            .py(ui::PAGE_Y);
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

/// Lay out the collected fields in rows of `columns`, as items.
fn flush(items: &mut Vec<AnyElement>, grid: &mut Vec<AnyElement>, columns: usize) {
    let columns = columns.max(1);
    let mut cells = std::mem::take(grid).into_iter().peekable();
    while cells.peek().is_some() {
        let row: Vec<AnyElement> = cells.by_ref().take(columns).collect();
        items.push(ui::grid_row(row, columns).into_any_element());
    }
}
