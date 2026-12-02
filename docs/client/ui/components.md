# UI components

Forms, settings, dialogs and the smaller overlays (notify list, paste prompt) are built from one small set of
components, measured with one set of spacing and text sizes. The code lives in `client/sanirc/src/ui.rs`.

Rules:

- **No ad-hoc numbers.** A gap, padding, text size or opacity in these views is one of the tokens below. If
  none fits, add a token here first, then in `ui.rs`.
- **No hand-built controls.** A button, text box, checkbox, radio button, banner or panel header is the
  component from `ui.rs`, not a local copy. A new kind of control is added to `ui.rs` and to this document.
- **Spacing grows with the distance in meaning.** Parts of one field are closer together than two fields,
  and two fields are closer together than two fieldsets: 4–6 px inside a field, 24 px between items,
  48 px between fieldsets, so each field reads as one group and doesn't crowd the next.

The chat view itself (lines, buffer list, user list, menu bar, popup menus) has its own measurements and is
not covered here.

## Tokens

### Spacing

| Token | px | Between |
|---|---|---|
| `TIGHT` | 4 | a control and its help text, help and error text, the options of a radio group, a table's header and its first row |
| `LABEL_GAP` | 6 | a field's label and its control |
| `INLINE` | 8 | things side by side: a checkbox or radio button and its label, a text box and its button, buttons in a group, table cells and table rows |
| `DIALOG_GAP` | 12 | the parts of a dialog: title, message, fields, error, buttons |
| `HEADING` | 16 | a fieldset's heading and its first item |
| `ITEM` | 24 | the items of a fieldset (fields, rows, tables, notes); the columns and rows of a grid |
| `SECTION` | 48 | two fieldsets |

| Padding | px (x / y) | Of |
|---|---|---|
| `PAGE_X` / `PAGE_Y` | 24 / 16 | page content: a settings page, a form |
| `BAR_X` / `BAR_Y` | 16 / 8 | bars: panel headers, footers, banners |
| `CONTROL_X` / `CONTROL_Y` | 8 / 4 | the inside of text boxes, dropdowns and buttons, so they line up in one row |
| `DIALOG` | 16 | a dialog, all sides |
| `BOX_X` | 12 (x only) | tabs and callouts |

### Text

| Token | Size | For |
|---|---|---|
| (default) | 14 px | labels, values, options, buttons, notes in dialogs |
| `TEXT_SMALL` | 12 px | help text, notes in forms, errors, table column headers, status text, navigation headings |
| `TEXT_TITLE` | 18 px | the title of a settings page |

Headings (fieldsets, panels, dialogs) are default size, bold.

| Colour (`theme`) | For |
|---|---|
| `text` | labels, values, headings |
| `dim` | help text, notes, placeholders, inactive tabs and navigation entries |
| `accent` | focus, the selected option, primary buttons |
| `error` | error text, the border of a field with an error, danger buttons |
| `warning` | banners that ask something or warn |

### Sizes

| Token | Value | For |
|---|---|---|
| `INDICATOR` | 16 px | the box of a checkbox, the circle of a radio button |
| `CHECK_INDENT` | 24 px (`INDICATOR` + `INLINE`) | help and error text under a checkbox, aligned with its label |
| `SQUARE` | 26 px | the width of a one-glyph button (↑ ↓ ✕) |
| `MAX_CONTROL_WIDTH` | 360 px | dropdowns |
| `DISABLED_OPACITY` | 0.4 | anything disabled |

## Components

### Buttons

`ui::button(id, label)`, with:

| Style | Use |
|---|---|
| (normal) | everything else |
| `.primary()` | the one action a group leads to (Save, Unlock, Send) |
| `.danger()` | an action that deletes something, in the prompt that confirms it |
| `.ghost()` | borderless, dim until hovered: a panel's close button (✕) |
| `.square()` | a one-glyph button, `SQUARE` wide (table row buttons) |

`.disabled(bool)` dims it to `DISABLED_OPACITY` and ignores clicks. `.on_click(…)` sets the handler. A group of
buttons is `INLINE` apart; at most one of them is primary.

### Text box

`ui::text_box(input, focused, error)`: the frame around a text input, with `CONTROL_X` / `CONTROL_Y` padding.
The border is `accent` while focused and `error` with an error. Without a width it takes the width of its field.

### Dropdown

The form's `select` widget: a text box frame with the current choice and `▾`, at most `MAX_CONTROL_WIDTH`
wide. Its border is `accent` while the menu is open. The menu is a popup menu as wide as the box.

### Checkbox and radio button

`ui::checkbox(checked)` and `ui::radio(selected)` draw the `INDICATOR`-sized box or circle (`accent` filled
when set). `ui::choice(id, indicator, label)` is the clickable row: indicator, `INLINE`, label. A radio group
is its options, `TIGHT` apart.

### Field

`ui::field(label, control)`, then `.help(text)` and `.error(text)`:

```
Label
↕ LABEL_GAP
[control]
↕ TIGHT
help text (small, dim)
↕ TIGHT
error text (small, red)
```

A checkbox field has no label above it: the checkbox row carries the label, and help and error text are
indented by `CHECK_INDENT`, under the label rather than under the box (`ui::check_field`).

### Fieldset

`ui::fieldset(heading)`: the heading (bold, with a line under it), `HEADING`, then the items `ITEM` apart.
Fieldsets on a page are `SECTION` apart. A fieldset without a heading is just its items.

### Note, help and error text

`ui::note(text)`: a paragraph that stands on its own in a fieldset (`TEXT_SMALL`, `dim`), spaced like any other
item. `ui::help(text)` and `ui::error_text(text)` belong to a field and sit under it, `TIGHT` apart.

### Wrapping text

Text that may wrap (help, notes, errors, field labels, callout messages) is a `ui::Text`, not a plain string
child. GPUI's own text element answers a size question without a width with whatever it measured last, and
draws the lines of its last measurement; inside flex layouts that left paragraphs drawn in more or fewer
lines than their box had room for, and the gaps around them uneven. `ui::Text` measures only from the width it
is given and draws the lines its box was sized for. A unit test lays out a settings page at many window widths
and checks every text's lines against its box, and that the box stays within the page.

**No maximum width on a flex column that holds wrapping text** (`max_w`, also with `w_full`). The layout then
measures the texts inside at their unwrapped width and keeps that, so they run out of their container. Limit
the width further out instead, as the settings panel does for its pages.

With `SANIRC_DEBUG_LAYOUT=1` in the environment, every `ui::Text` box is outlined in red.

### Table

The form's `repeat` with `style = "table"`: a header row of column labels (`TEXT_SMALL`), `TIGHT`, then one row
per record. Cells and rows are `INLINE` apart; each row ends with its `↑ ↓ ✕` square buttons. The add button
sits under the rows, `INLINE` below. Errors of a row follow it as error text.

### Tabs

`ui::tab(id, title, selected, marked)`: the pages of a form, titles in a row under the page title (`TIGHT`
apart, padded `BOX_X` / `LABEL_GAP`), an `accent` underline on the selected one, a red dot on a page with an
error.

### Bars

`ui::bar(edge)`: a full-width row with `BAR_X` / `BAR_Y` padding, items `INLINE` apart, and a border on the
edge facing the content (`Edge::Top` for a footer, `Edge::Bottom` for a header or a banner over the content).

- **Panel header** (`ui::panel_header(title, close)`): the bold title and a ghost ✕ button.
- **Footer**: the buttons of a panel (Save, Revert, …) and its status text.
- **Banner** (`ui::banner(edge, tone, message)`): a question or warning that needs an answer, on a
  `background` strip; the message (one line, in `warning`) takes the free width, its buttons follow. The
  settings' "unsaved changes" and "delete network?" prompts, the paste prompt.

### Callout

`ui::callout(tone, message)`: a bordered box inside page content, `PAGE_X` from the sides, padded
`BOX_X` / `BAR_Y`, the message and its buttons in a row. For the state of something on the page that comes
with actions, e.g. the password store on the Passwords page. The tone is `Info` (plain text) or `Warning`.

### Page title and links

- `ui::page_title(text)`: `TEXT_TITLE`, `PAGE_X` from the side, `PAGE_Y` above and `INLINE` below.
- `ui::link(id, text)`: small dim text that turns into a link on hover, for the way out of a panel (e.g.
  "Open settings folder").

## How form layouts map to components

| Layout | Component |
|---|---|
| `[[page]]` | a tab |
| `[[fieldset]]` | fieldset |
| `field` (text, number, list, secret) | field with a text box (a secret field adds a Clear button) |
| `field` with `widget = "checkbox"` / `"toggle"` | checkbox field |
| `field` with `widget = "radio"` | field with a radio group |
| `field` with `widget = "select"` | field with a dropdown |
| `row` | its fields side by side, `ITEM` apart, sharing the width |
| `columns = N` | fields in a grid of N columns, `ITEM` apart both ways |
| `repeat` | table, inside a field (label, help, error) |
| `note` | note |
| `action` | button |

Layout authors don't set spacing: a layout chooses the grouping (fieldsets, rows, columns), and the spacing
follows from it. A note that explains a single field belongs in that field's `help`, not in a `note` item.
