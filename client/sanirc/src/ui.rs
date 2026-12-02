//! Shared UI components and the measurements they use, as specified in
//! `docs/client/ui/components.md`: buttons, text boxes, checkboxes and radio
//! buttons, fields, fieldsets, notes, tabs, bars, banners and callouts.
//!
//! Forms, settings, dialogs and overlays use these instead of building their
//! own, and take every gap, padding and text size from the tokens here.

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, Pixels, SharedString, Stateful,
    Window, div, prelude::*, px,
};

use crate::theme;

// ------------------------------------------------------------ spacing

/// A control and its help text, help and error text, radio options, a
/// table's header and its first row.
pub const TIGHT: Pixels = px(4.);
/// A field's label and its control.
pub const LABEL_GAP: Pixels = px(6.);
/// Side by side: an indicator and its label, a text box and its button,
/// buttons in a group, table cells and rows.
pub const INLINE: Pixels = px(8.);
/// A fieldset's heading and its first item.
pub const HEADING: Pixels = px(16.);
/// The items of a fieldset; the columns and rows of a grid.
pub const ITEM: Pixels = px(24.);
/// Two fieldsets.
pub const SECTION: Pixels = px(48.);

/// Padding of page content (a settings page, a form).
pub const PAGE_X: Pixels = px(24.);
pub const PAGE_Y: Pixels = px(16.);
/// Padding of bars: panel headers, footers, banners.
pub const BAR_X: Pixels = px(16.);
pub const BAR_Y: Pixels = px(8.);
/// Padding inside text boxes, dropdowns and buttons, so they line up.
pub const CONTROL_X: Pixels = px(8.);
pub const CONTROL_Y: Pixels = px(4.);
/// Padding of a dialog.
pub const DIALOG: Pixels = px(16.);
/// Between the parts of a dialog (title, message, fields, buttons).
pub const DIALOG_GAP: Pixels = px(12.);
/// Horizontal padding of tabs and callouts.
pub const BOX_X: Pixels = px(12.);

// --------------------------------------------------------------- text

/// Help text, notes, errors, table headers, status, navigation headings.
pub const TEXT_SMALL: Pixels = px(12.);
/// The title of a settings page.
pub const TEXT_TITLE: Pixels = px(18.);

// -------------------------------------------------------------- sizes

/// The box of a checkbox, the circle of a radio button.
pub const INDICATOR: Pixels = px(16.);
/// Help and error text under a checkbox: aligned with its label.
pub const CHECK_INDENT: Pixels = px(16. + 8.);
/// The width of a one-glyph button.
pub const SQUARE: Pixels = px(26.);
/// Dropdowns.
pub const MAX_CONTROL_WIDTH: Pixels = px(360.);
/// Anything disabled.
pub const DISABLED_OPACITY: f32 = 0.4;

// ------------------------------------------------------------ buttons

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonStyle {
    Normal,
    Primary,
    Danger,
    Ghost,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A button; see [`button`].
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    style: ButtonStyle,
    square: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

/// A button, normal unless made [`primary`](Button::primary),
/// [`danger`](Button::danger) or [`ghost`](Button::ghost).
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        style: ButtonStyle::Normal,
        square: false,
        disabled: false,
        on_click: None,
    }
}

impl Button {
    /// The one action a group leads to (Save, Unlock, Send).
    pub fn primary(mut self) -> Self {
        self.style = ButtonStyle::Primary;
        self
    }

    /// Deletes something, in the prompt that confirms it.
    pub fn danger(mut self) -> Self {
        self.style = ButtonStyle::Danger;
        self
    }

    /// Borderless and dim until hovered: a panel's close button.
    pub fn ghost(mut self) -> Self {
        self.style = ButtonStyle::Ghost;
        self
    }

    /// One glyph, [`SQUARE`] wide.
    pub fn square(mut self) -> Self {
        self.square = true;
        self
    }

    /// Dimmed, and clicks are ignored.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let filled = |d: Stateful<Div>, color: Hsla| {
            d.bg(color)
                .border_color(color)
                .text_color(gpui::white())
                .hover(move |s| s.bg(color.opacity(0.85)))
        };
        let enabled = !self.disabled;
        div()
            .id(self.id)
            .flex_none()
            .flex()
            .justify_center()
            .py(CONTROL_Y)
            .rounded_sm()
            .border_1()
            .map(|d| {
                if self.square {
                    d.w(SQUARE)
                } else {
                    d.px(CONTROL_X)
                }
            })
            .map(|d| match self.style {
                ButtonStyle::Normal => d
                    .border_color(theme::border())
                    .when(enabled, |d| d.hover(|s| s.bg(theme::selection()))),
                ButtonStyle::Primary => filled(d, theme::accent()),
                ButtonStyle::Danger => filled(d, theme::error()),
                ButtonStyle::Ghost => d
                    .border_color(gpui::transparent_black())
                    .text_color(theme::dim())
                    .when(enabled, |d| {
                        d.hover(|s| s.bg(theme::selection()).text_color(theme::text()))
                    }),
            })
            .child(self.label)
            .map(|d| match self.on_click {
                Some(f) if enabled => d.cursor_pointer().on_click(f),
                _ if enabled => d.cursor_pointer(),
                _ => d.opacity(DISABLED_OPACITY).cursor_default(),
            })
    }
}

// ----------------------------------------------------------- controls

/// The frame of a text box or dropdown: `active` while focused (or open).
pub fn control_frame(active: bool, error: bool) -> Div {
    div()
        .px(CONTROL_X)
        .py(CONTROL_Y)
        .bg(theme::background())
        .border_1()
        .border_color(if error {
            theme::error()
        } else if active {
            theme::accent()
        } else {
            theme::border()
        })
        .rounded_sm()
}

/// A text input in its frame. Without a width the caller gives, it takes the
/// width of its field (the field is a flex column and stretches it).
pub fn text_box(input: impl IntoElement, focused: bool, error: bool) -> Div {
    control_frame(focused, error).min_w_0().child(input)
}

/// The box of a checkbox, with a tick when set.
pub fn checkbox(checked: bool) -> Div {
    indicator().rounded_sm().text_size(px(11.)).map(|d| {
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

/// The circle of a radio button, with a dot when set.
pub fn radio(selected: bool) -> Div {
    indicator().rounded_full().map(|d| {
        if selected {
            d.bg(theme::accent())
                .border_color(theme::accent())
                .child(div().size(px(6.)).rounded_full().bg(gpui::white()))
        } else {
            d.bg(theme::background()).border_color(theme::dim())
        }
    })
}

fn indicator() -> Div {
    div()
        .size(INDICATOR)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .border_1()
}

/// A clickable checkbox or radio row: the indicator, then its label. The
/// caller adds the click handler.
pub fn choice(
    id: impl Into<ElementId>,
    indicator: Div,
    label: Option<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(INLINE)
        .cursor_pointer()
        .child(indicator)
        .children(label)
}

/// The options of a radio group, [`TIGHT`] apart.
pub fn radio_group(options: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div().flex().flex_col().gap(TIGHT).children(options)
}

// ------------------------------------------------------------- fields

/// A field: its label, control, help and error text; see [`field`].
#[derive(IntoElement)]
pub struct Field {
    label: Option<SharedString>,
    control: AnyElement,
    help: Option<SharedString>,
    error: Option<SharedString>,
    check: bool,
}

/// A field with its label above the control (none without a label).
pub fn field(label: Option<SharedString>, control: impl IntoElement) -> Field {
    Field {
        label,
        control: control.into_any_element(),
        help: None,
        error: None,
        check: false,
    }
}

/// A checkbox field: the [`choice`] row carries the label, and help and error
/// text are indented under the label.
pub fn check_field(choice: impl IntoElement) -> Field {
    Field {
        check: true,
        ..field(None, choice)
    }
}

impl Field {
    pub fn help(mut self, text: Option<impl Into<SharedString>>) -> Self {
        self.help = text.map(Into::into);
        self
    }

    pub fn error(mut self, text: Option<impl Into<SharedString>>) -> Self {
        self.error = text.map(Into::into);
        self
    }
}

impl RenderOnce for Field {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let details = (self.help.is_some() || self.error.is_some()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(TIGHT)
                .pt(TIGHT)
                .when(self.check, |d| d.pl(CHECK_INDENT))
                .children(self.help.map(help))
                .children(self.error.map(error_text))
        });
        div()
            .flex()
            .flex_col()
            .children(self.label.map(|l| div().pb(LABEL_GAP).child(Text::new(l))))
            .child(self.control)
            .children(details)
    }
}

/// Help text under a field.
pub fn help(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(TEXT_SMALL)
        .text_color(theme::dim())
        .child(Text::new(text))
}

/// Error text under a field (or a table row, or a dialog's fields).
pub fn error_text(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(TEXT_SMALL)
        .text_color(theme::error())
        .child(Text::new(text))
}

/// A paragraph standing on its own in a fieldset.
pub fn note(text: impl Into<SharedString>) -> Div {
    help(text)
}

// ---------------------------------------------------------- fieldsets

/// A fieldset: its heading, then its items [`ITEM`] apart; see [`fieldset`].
#[derive(IntoElement)]
pub struct Fieldset {
    heading: Option<SharedString>,
    items: Vec<AnyElement>,
}

/// A fieldset with an optional heading. Add the items as children.
pub fn fieldset(heading: Option<SharedString>) -> Fieldset {
    Fieldset {
        heading,
        items: Vec::new(),
    }
}

impl ParentElement for Fieldset {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.items.extend(elements);
    }
}

impl RenderOnce for Fieldset {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .children(self.heading.map(|h| {
                div()
                    .mb(HEADING)
                    .pb(TIGHT)
                    .border_b_1()
                    .border_color(theme::border())
                    .font_weight(FontWeight::BOLD)
                    .child(h)
            }))
            .child(div().flex().flex_col().gap(ITEM).children(self.items))
    }
}

/// Elements side by side, [`ITEM`] apart, sharing the width; `pad_to` adds
/// empty cells so a short last row of a grid keeps its column widths.
pub fn grid_row(cells: Vec<AnyElement>, pad_to: usize) -> Div {
    let n = cells.len();
    div()
        .flex()
        .flex_row()
        .gap(ITEM)
        .children(cells.into_iter().map(|c| div().flex_1().min_w_0().child(c)))
        .children((n..pad_to).map(|_| div().flex_1()))
}

// ------------------------------------------------------- page, tabs

/// The title of a settings page, above its tabs or content.
pub fn page_title(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(PAGE_X)
        .pt(PAGE_Y)
        .pb(INLINE)
        .text_size(TEXT_TITLE)
        .child(text.into())
}

/// A page tab; `marked` adds a red dot (the page has an error).
pub fn tab(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    selected: bool,
    marked: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(TIGHT)
        .px(BOX_X)
        .py(LABEL_GAP)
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
        .child(title.into())
        .when(marked, |d| {
            d.child(div().text_color(theme::error()).child("●"))
        })
}

/// A small dim text link (e.g. "Open settings folder").
pub fn link(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .text_size(TEXT_SMALL)
        .text_color(theme::dim())
        .cursor_pointer()
        .hover(|s| s.text_color(theme::link()).underline())
        .child(text.into())
}

// --------------------------------------------------- bars and boxes

/// The edge of a bar that faces the content, where its border is.
#[derive(Clone, Copy)]
pub enum Edge {
    /// A footer, or a banner under the content.
    Top,
    /// A header, or a banner over the content.
    Bottom,
}

/// What a banner or callout says: plain, or a question or warning.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warning,
}

impl Tone {
    fn color(self) -> Hsla {
        match self {
            Tone::Info => theme::text(),
            Tone::Warning => theme::warning(),
        }
    }
}

/// A full-width bar: a panel header, a footer or a banner.
pub fn bar(edge: Edge) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(INLINE)
        .px(BAR_X)
        .py(BAR_Y)
        .border_color(theme::border())
        .map(|d| match edge {
            Edge::Top => d.border_t_1(),
            Edge::Bottom => d.border_b_1(),
        })
}

/// A panel's header: its title and a close button.
pub fn panel_header(
    title: impl Into<SharedString>,
    close_id: impl Into<ElementId>,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    bar(Edge::Bottom)
        .child(
            div()
                .flex_1()
                .font_weight(FontWeight::BOLD)
                .child(title.into()),
        )
        .child(button(close_id, "✕").ghost().on_click(on_close))
}

/// A question or warning that needs an answer, as a bar; the caller adds
/// its buttons.
pub fn banner(edge: Edge, tone: Tone, message: impl Into<SharedString>) -> Div {
    bar(edge).bg(theme::background()).child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(tone.color())
            .child(message.into()),
    )
}

/// A bordered box inside page content: the state of something on the page,
/// with its actions (the caller adds the buttons).
pub fn callout(tone: Tone, message: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .mx(PAGE_X)
        .px(BOX_X)
        .py(BAR_Y)
        .flex()
        .flex_row()
        .items_center()
        .gap(INLINE)
        .rounded_sm()
        .border_1()
        .border_color(theme::border())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(tone.color())
                .child(Text::new(message)),
        )
}

// --------------------------------------------------------------- text

/// Wrapped text, in the inherited text style, for help text, notes, labels
/// and other paragraphs.
///
/// GPUI's own text element doesn't suit text that wraps inside flex
/// layouts. Asked for its size without a width (min- or max-content), it
/// answers with the size it last measured at some other width, and it draws
/// the lines of whichever measurement came last. The layout engine caches
/// these answers as if they depended only on the question, so a paragraph
/// could be drawn in three lines in a box of two, or the other way round,
/// and the gaps around it went uneven.
///
/// Here every measurement depends only on the width it is given, and the
/// lines are drawn as wrapped for the box's final width.
pub struct Text {
    text: SharedString,
    #[cfg(test)]
    probe: Option<Probe>,
}

/// What a test can see of a drawn [`Text`]: its box and the height of the
/// lines drawn in it.
#[cfg(test)]
pub type Probe = std::rc::Rc<std::cell::RefCell<Option<(gpui::Bounds<Pixels>, Pixels)>>>;

impl Text {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            #[cfg(test)]
            probe: None,
        }
    }

    #[cfg(test)]
    fn probed(mut self, probe: Probe) -> Self {
        self.probe = Some(probe);
        self
    }
}

/// `SANIRC_DEBUG_LAYOUT=1`: outline the box of every [`Text`], to check that
/// its lines fill it.
fn debug_layout() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("SANIRC_DEBUG_LAYOUT").is_some_and(|v| v == "1"))
}

/// The text shaped for one wrap width (`None`: unwrapped).
struct Shaped {
    wrap: Option<Pixels>,
    lines: Vec<gpui::WrappedLine>,
    size: gpui::Size<Pixels>,
}

/// What [`Text`] keeps between layout and paint.
pub struct TextState {
    font_size: Pixels,
    line_height: Pixels,
    runs: Vec<gpui::TextRun>,
    /// Every width it was shaped for in this frame.
    shaped: std::rc::Rc<std::cell::RefCell<Vec<Shaped>>>,
}

impl TextState {
    /// The size at `wrap`, shaping the text if this width is new.
    fn shape(
        shaped: &std::cell::RefCell<Vec<Shaped>>,
        text: &SharedString,
        wrap: Option<Pixels>,
        font_size: Pixels,
        line_height: Pixels,
        runs: &[gpui::TextRun],
        window: &Window,
    ) -> gpui::Size<Pixels> {
        if let Some(s) = shaped.borrow().iter().find(|s| s.wrap == wrap) {
            return s.size;
        }
        let lines: Vec<gpui::WrappedLine> = window
            .text_system()
            .shape_text(text.clone(), font_size, runs, wrap, None)
            .map(|lines| lines.into_iter().collect())
            .unwrap_or_default();
        let mut size = gpui::Size::<Pixels>::default();
        for line in &lines {
            let line_size = line.size(line_height);
            size.height += line_size.height;
            size.width = size.width.max(line_size.width).ceil();
        }
        shaped.borrow_mut().push(Shaped { wrap, lines, size });
        size
    }
}

impl IntoElement for Text {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for Text {
    type RequestLayoutState = TextState;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (gpui::LayoutId, TextState) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style
            .line_height
            .to_pixels(font_size.into(), window.rem_size());
        let state = TextState {
            font_size,
            line_height,
            runs: vec![style.to_run(self.text.len())],
            shaped: Default::default(),
        };
        let (text, runs, shaped) = (self.text.clone(), state.runs.clone(), state.shaped.clone());
        let layout_id = window.request_measured_layout(
            gpui::Style::default(),
            move |known, available, window, _| {
                let wrap = known.width.or(match available.width {
                    gpui::AvailableSpace::Definite(width) => Some(width),
                    // As narrow as it gets: it may wrap anywhere.
                    gpui::AvailableSpace::MinContent => Some(px(0.)),
                    gpui::AvailableSpace::MaxContent => None,
                });
                TextState::shape(&shaped, &text, wrap, font_size, line_height, &runs, window)
            },
        );
        (layout_id, state)
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<Pixels>,
        _: &mut TextState,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        state: &mut TextState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Draw the measurement the box was made from: its lines fill the
        // box's height and fit its width. (Rounding to whole pixels can make
        // the box a fraction narrower or wider than the width it was
        // measured at, so the width alone can't tell.) Of several, the one
        // wrapped closest to the box's width; with none, wrap for the box.
        let size = bounds.size;
        let fits = |s: &Shaped| {
            (s.size.height - size.height).abs() < px(1.) && s.size.width <= size.width + px(1.)
        };
        let distance = |s: &Shaped| {
            s.wrap
                .map_or(f32::INFINITY, |w| (w - size.width).abs().into())
        };
        let found = state
            .shaped
            .borrow()
            .iter()
            .enumerate()
            .filter(|(_, s)| fits(s))
            .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))
            .map(|(i, _)| i);
        let width = size.width;
        let index = match found {
            Some(i) => i,
            None => {
                TextState::shape(
                    &state.shaped,
                    &self.text,
                    Some(width),
                    state.font_size,
                    state.line_height,
                    &state.runs,
                    window,
                );
                state.shaped.borrow().len() - 1
            }
        };
        let shaped = state.shaped.borrow();
        let align = window.text_style().text_align;
        let mut origin = bounds.origin;
        for line in &shaped[index].lines {
            line.paint(origin, state.line_height, align, Some(bounds), window, cx)
                .ok();
            origin.y += line.size(state.line_height).height;
        }
        if debug_layout() {
            window.paint_quad(gpui::outline(
                bounds,
                theme::error(),
                gpui::BorderStyle::Solid,
            ));
        }
        #[cfg(test)]
        if let Some(probe) = &self.probe {
            *probe.borrow_mut() = Some((bounds, origin.y - bounds.origin.y));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Bounds, Context, TestAppContext, point, size};

    use super::*;

    const LONG: [&str; 4] = [
        "The keyring is tied to this computer and your account on it: a portable copy on a USB stick should use the encrypted file instead.",
        "The encrypted file asks for its master password when sanirc starts. A forgotten master password can't be recovered; you would set the network passwords again (they can be reset through the network's services).",
        "The plain text file can be read by anyone who gets hold of it, including from backups.",
        "Collapsed: a run of them shows as one line naming who joined, left or quit; click it to see them all. Each network (Advanced) and each channel (its context menu) can override this. Logs always get every line.",
    ];

    /// A drawn text: its box and the height of the lines drawn in it.
    type Drawn = Probe;

    /// Small text that can be checked once drawn.
    fn probe(text: &'static str, probes: &mut Vec<Drawn>) -> Div {
        let probe = Probe::default();
        probes.push(probe.clone());
        div()
            .text_size(TEXT_SMALL)
            .child(Text::new(text).probed(probe))
    }

    /// The settings panel around a form, as `settings.rs` and `form.rs`
    /// build it, with the texts in the places forms put them, and a few
    /// more: in a flex row, in a column that doesn't stretch, in grid cells.
    fn page(probes: &mut Vec<Drawn>) -> Div {
        let mut sets = Vec::new();
        for t in LONG {
            let field = div()
                .flex()
                .flex_col()
                .child(div().pb(LABEL_GAP).child("Label"))
                .child(radio_group([choice("a", radio(true), Some("One".into()))]))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(TIGHT)
                        .pt(TIGHT)
                        .child(probe(t, probes)),
                );
            let row = div()
                .flex()
                .flex_row()
                .gap(INLINE)
                .child(checkbox(true))
                .child(probe(t, probes));
            let unstretched = div()
                .flex()
                .flex_col()
                .items_start()
                .child(probe(t, probes));
            let grid = grid_row(
                vec![
                    probe(t, probes).into_any_element(),
                    probe(t, probes).into_any_element(),
                ],
                2,
            );
            sets.push(
                fieldset(Some("Heading".into()))
                    .child(probe(t, probes))
                    .child(field)
                    .child(row)
                    .child(unstretched)
                    .child(grid),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(SECTION)
            .px(PAGE_X)
            .py(PAGE_Y)
            .children(sets);
        let panel = div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().child("Settings"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(div().w(px(200.)).flex_none())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(page_title("Passwords"))
                            .child(
                                div().flex_1().min_h_0().child(
                                    div().size_full().flex().flex_col().child(
                                        div()
                                            .id("scroll")
                                            .flex_1()
                                            .min_h_0()
                                            .overflow_y_scroll()
                                            .child(body),
                                    ),
                                ),
                            )
                            .child(div().child("Footer")),
                    ),
            );
        // Centred in the window like `Workspace::render_settings`.
        div().relative().size_full().child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(1024.))
                        .h(gpui::relative(0.85))
                        .mx_4()
                        .child(panel),
                ),
        )
    }

    struct Page(Rc<RefCell<Vec<Drawn>>>);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut probes = self.0.borrow_mut();
            probes.clear();
            page(&mut probes)
        }
    }

    /// Text is drawn in as many lines as its box has room for, no fewer and
    /// no more, wherever it is placed and however wide the window is.
    #[gpui::test]
    fn wrapped_text_fills_its_box(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        for width in (0..2000).map(|w| 600. + w as f32 * 0.5) {
            let probes = Rc::new(RefCell::new(Vec::new()));
            let view = probes.clone();
            cx.draw(point(px(0.), px(0.)), size(px(width), px(800.)), |_, cx| {
                cx.new(|_| Page(view))
            });
            for (i, probe) in probes.borrow().iter().enumerate() {
                let (bounds, height): (Bounds<Pixels>, Pixels) = probe.borrow().expect("drawn");
                assert!(
                    (height - bounds.size.height).abs() < px(0.5),
                    "window {width}: text {i} drawn {height:?} tall in a box of {:?}",
                    bounds.size
                );
                // Wrapped within the page: the frame (the window less its
                // margins, at most 1024) less the navigation and padding.
                let page = px(width.min(1024. + 32.) - 32. - 200.) - PAGE_X * 2.;
                assert!(
                    bounds.size.width <= page + px(0.5),
                    "window {width}: text {i} is {:?} wide",
                    bounds.size.width
                );
            }
        }
    }
}
