# Forms and Wizards

Settings dialogs, the network editor and setup wizards are not hand-built one by one. Each form has a
**contract** defined in code (what the form must provide) and a **layout** defined in TOML (how it looks).
One generic form engine renders the layout and checks it against the contract.

| Part | Priority |
|---|---|
| Form engine with contract validation (powers the settings UI and network editor) | P1 |
| Wizards (multi-page forms with actions) | P1 |
| User overrides of built-in layouts | P2 |
| Plugin-provided forms | P2 (with [plugins](../extensibility/plugins.md), deferred) |

## Why

- **One place for the settings UI.** Adding a setting means one contract entry plus one line of layout, not new UI code.
- **Specialised forms and wizards for free.** A "Set up Twitch" wizard is a contract, a layout file and a few
  named actions (see [Twitch setup](#example-twitch-setup-wizard)).
- **Plugins later.** Plugins can describe their settings UI the same way, without touching GPUI.
- **Tweakable.** Advanced users can rearrange a form without recompiling.

## Contract (code) vs layout (TOML)

### Contract: the required definition

Every form `id` has a contract registered in code. It lists the form's **fields**:

- **name**: local to the form, e.g. `nick`, `servers`, `remote_media`
- **type**:
  - `string`, `bool`, `int`, `enum(values…)`, `duration`, `path`, `color`
  - `secret`: kept in the [password store](storage.md#secrets), never in `networks.toml` or `settings.toml`
  - `list<T>`
  - records: named groups of fields, e.g. `server { host: string, port: int, tls: bool }`
- **constraints**: range, regex, non-empty, max length, and conditional ones (e.g. "non-empty when `login_mode`
  is `paste_token`")
- **default** and **description** (the description is the default help text)
- the **actions** the form may use, and the **conditions** the code supports

The contract is also where fields are bound to settings and records. For example, the `network.edit` contract's
field `nick` reads and writes the network-scope setting `irc.nick` (see [settings](settings.md)). The TOML never
sees setting keys. It only knows field names, so internal keys can be renamed without breaking layouts.

The code that consumes a form's values relies on the contract. A layout cannot change a type, add values
the code would have to understand, or leave out something the code needs.

**Every contract field must appear in the layout**, either visible or as a [hidden field](#hidden-fields).
Nothing is implicitly optional. Leaving a field out of view is always an explicit decision in the layout.

### Layout: the presentation

The layout decides: order and grouping (pages, fieldsets, rows, columns), labels, placeholders, help text,
widget choice from the compatible ones, widths, show/hide conditions, and where action buttons go.

It doesn't decide spacing, sizes or colours: each layout item is drawn with a shared component, and the
spacing follows from the grouping (see [UI components](../ui/components.md#how-form-layouts-map-to-components)).

## Layout format

### Structure

To keep TOML readable, nesting is limited to three levels:

```
[[page]]            optional; tabs in a form, steps in a wizard
  [[page.fieldset]] titled group; may set columns = N for a grid
    [[page.fieldset.item]]  one of: field, row, repeat, action, note
```

A single-page form may leave out `page` and use top-level `[[fieldset]]` / `[[fieldset.item]]`.

Items are one ordered array, and each item's kind follows from which key it has. This is because TOML cannot
keep the relative order of *different* arrays of tables, e.g. fields interleaved with rows.

| Item | Keys | Meaning |
|---|---|---|
| field | `field = "<name>"`, `label`, `placeholder`, `help`, `widget`, `width`, `visible_if`, `enabled_if` | One input bound to a contract field |
| hidden field | `field = "<name>"`, `hidden = true`, optional `value` | A field that is defined but never shown (see [hidden fields](#hidden-fields)) |
| row | `row = [ { field = … }, … ]` | Several fields side by side (inline tables) |
| repeat | `repeat = "<list field>"`, `style = "table" \| "stack"`, `add_label`, `columns = [ { field = … }, … ]`, `min`, `max` | An editable repetition over a `list<record>`, e.g. the server list |
| action | `action = "<name>"`, `label`, `visible_if` | A button running a named action from code |
| note | `note = "<text>"` | Static explanatory text |

### Example

This is abbreviated. The real `network.edit` contract has more fields, and each of them would have to appear,
visible or hidden.

```toml
id = "network.edit"
version = 1
title = "Edit network"

[[fieldset]]
label = "Identity"
columns = 2

[[fieldset.item]]
field = "nick"
label = "Nickname"
placeholder = "alice"

[[fieldset.item]]
field = "alt_nicks"
label = "Alternative nicknames"

[[fieldset.item]]
row = [
  { field = "username", label = "Username" },
  { field = "realname", label = "Real name", placeholder = "Alice Liddell" },
]

[[fieldset]]
label = "Servers"

[[fieldset.item]]
repeat = "servers"
style = "table"
add_label = "Add server"
min = 1
columns = [
  { field = "host", label = "Host", placeholder = "irc.example.org" },
  { field = "port", label = "Port", width = 8 },
  { field = "tls", label = "TLS" },
]

[[fieldset]]
label = "Login"

[[fieldset.item]]
field = "auth_method"
widget = "select"

[[fieldset.item]]
field = "password"
widget = "password"
visible_if = { field = "auth_method", in = ["server_password", "sasl_plain", "sasl_scram", "nickserv"] }

[[fieldset.item]]
action = "cert.generate"
label = "Generate client certificate"
visible_if = { field = "auth_method", equals = "sasl_external" }

[[fieldset]]
label = "Privacy"

[[fieldset.item]]
field = "remote_media"
widget = "checkbox"
label = "Load remote media on this network"
help = "Emotes, badges and image previews are downloaded from third-party servers, which can see your IP address."
```

### Hidden fields

A layout keeps a contract field out of view by declaring it hidden. It must still be declared.

```toml
[[fieldset.item]]
field = "throttle"
hidden = true
value = false        # forced: always saved as false; the user can't change it in this form

[[fieldset.item]]
field = "encoding_fallback"
hidden = true        # no value: left untouched (stored value kept; contract default for a new record)
```

| Form | Meaning |
|---|---|
| `hidden = true` with `value` | A **non-overridable value**. Each time the form is committed, the field is set to `value`. |
| `hidden = true` without `value` | **Untouched.** The form doesn't edit the field. An existing value is kept. A new record gets the contract default. |

Rules:
- `value` must match the field's contract type and constraints, e.g. a valid enum value or an in-range int.
- `secret` fields can be hidden but cannot have a `value`. Secrets never appear in TOML.
- Conditions may refer to hidden fields. A hidden field with a `value` behaves like a constant in conditions.
- `value` on a visible field is not allowed (see validation). Initial values come from the contract default
  or the stored value.

### Widgets and compatible types

If `widget` is omitted, each type has a default widget.

| Widget | Allowed contract types |
|---|---|
| `text` | string |
| `multiline` | string, list<string> (one per line) |
| `password` | secret |
| `checkbox`, `toggle` | bool |
| `number`, `slider` | int (slider requires a range constraint) |
| `select`, `radio` | enum |
| `list` | list of a scalar type |
| `duration` | duration |
| `path` | path (opens a native file/folder picker) |
| `color` | color |
| Named custom widgets, e.g. `channel_list`, `cert_info`, `keybinding_editor` | Each declares the type it edits |

Complex editors, such as the keybinding editor or certificate details, are hand-written components that a
layout places by name. Simple repetitions like server lists use `repeat`.

### Conditions

The language is deliberately small and fixed, not a general expression language:

- `visible_if` / `enabled_if` take `{ field, equals }`, `{ field, not_equals }` or `{ field, in = [...] }`.
- Combine conditions with `{ all = [...] }` or `{ any = [...] }`.

If something needs real logic, it belongs in a named action in code.

### Actions

Buttons and wizard steps can trigger **named actions registered in code**. A layout can only use the actions its
contract allows.

| Action | Does |
|---|---|
| `cert.generate`, `cert.import`, `cert.delete` | Client certificate management. Not used for now: the certificate library has its own settings page (see [connection](../protocol/connection.md#client-certificates)), and the network form picks from it with a `select` whose options come from the library at runtime (`FieldDef::choice`). |
| `network.test_connection` | Try to connect and register, then report the result |
| `network.create` / `network.save` | Commit the collected values |
| `oauth.device_flow` | Run a browser-based OAuth login (see [below](#oauth-via-the-system-browser)) |
| `twitch.validate_token` | Check a token and fill in the login name |

Each action declares the fields it reads and writes. For example, `oauth.device_flow` writes `token` (a secret),
and `twitch.validate_token` writes `nick`.

## Validation

Every layout is checked against its contract when it is loaded.

| Finding | Severity | Effect |
|---|---|---|
| TOML syntax error | **Error** | The layout is unusable |
| A contract field is missing from the layout (neither visible nor hidden) | **Error** | The code would lack a value |
| A hidden field's `value` doesn't match its type or constraints, or a `secret` field has a `value` | **Error** | |
| A field's widget doesn't match its contract type (e.g. `checkbox` on `nick: string`) | **Error** | |
| The same field is placed twice | **Error** | Two inputs for one value would be ambiguous |
| A field placed in a `repeat` is not part of that list's record type | **Error** | |
| An action is unknown or not allowed by the contract | **Error** | |
| A condition refers to an unknown field, or compares with a value of the wrong type (e.g. a non-existent enum value) | **Error** | |
| The layout has a field name the contract doesn't know | **Warning** | It is rendered disabled, with a "not used" marker. Its value is never saved. |
| Unknown property on an item (e.g. `lable`) | **Warning** | Ignored. The message suggests the closest known property ("did you mean `label`?"). |
| `value` on a field that isn't hidden | **Warning** | Ignored |
| The override's `version` is older than the built-in layout's | Info | One-time notice. The override is still used. |

Messages include the file, line and column, e.g. *forms/network.edit.toml:23:1: widget "checkbox" can't edit
field `nick` (string)*.

## Built-in layouts and overrides

- Built-in layouts are **compiled into the binary**.
- A file `forms/<id>.toml` in the config dir **overrides** the built-in layout with that `id`. The contract
  always comes from code.
- **Deleting the override restores the default.** No regeneration step is needed.
- `/form export <id>` writes the built-in layout to `forms/<id>.toml` as a starting point.
  `/form reset <id>` moves the override aside (see below).

Defaults are not written to disk on first start, because copies on disk go stale when the app is upgraded and
contracts gain or rename fields.

## When a layout has errors

Showing a form must never close the app.

### Built-in layouts

- Every built-in layout is checked against its contract in a unit test, so a broken built-in fails CI and
  can't ship.
- If one fails anyway at runtime, that is a bug. Debug builds panic. Release builds show the error
  container (below) with a "report a bug" link instead of a restore button.

### Overrides

- **At startup,** every override is checked. Any with errors are listed in a single notice ("2 custom forms have
  errors and won't be used"), with links to the details.
- **When a form with a broken override is opened,** an **error container** is shown in its place. It contains:
  - the list of errors, with file, line and column
  - **Use default for now**: render the built-in layout for this session and leave the file untouched
  - **Restore default**: rename the override to `forms/<id>.toml.bak-<timestamp>` (never deleted, so no
    work is lost) and render the built-in layout
  - **Open file** and **Reload** (re-check after editing)
- **Warnings only:** the form renders normally. A dismissable strip lists the warnings, and unused fields show
  their "not used" marker inline.
- **Escape hatch:** the `--safe-mode` command-line flag ignores all overrides. This is useful if a broken
  override is somehow in the way of fixing it.

Closing the app is never the reaction. The broken form might be the settings form itself, and quitting would
also drop live connections over something that has nothing to do with chatting.

## Wizards

A wizard is a form with `kind = "wizard"`, ordered pages, and a final **commit action**.

- Values are collected in a **draft**. Nothing is saved until the commit action succeeds. Cancel discards the draft.
- A page can run an action before continuing, e.g. OAuth login or a connection test, and stays put if it fails.
- A field can require an **explicit choice** with `required_choice = true`: a radio group with no preselected
  value. Use it for consent questions where no default is defensible, e.g. enabling a third-party emote
  service or auto-loading image links from any domain.

### Example: Twitch setup wizard

```toml
id = "wizard.twitch"
kind = "wizard"
version = 1
title = "Set up Twitch chat"

[[page]]
title = "Log in"

[[page.fieldset]]

[[page.fieldset.item]]
field = "login_mode"          # enum: oauth | paste_token | anonymous
widget = "radio"

[[page.fieldset.item]]
action = "oauth.device_flow"
label = "Log in with Twitch in your browser"
visible_if = { field = "login_mode", equals = "oauth" }

[[page.fieldset.item]]
field = "token"
widget = "password"
visible_if = { field = "login_mode", equals = "paste_token" }

[[page]]
title = "Emotes and images"

[[page.fieldset]]

[[page.fieldset.item]]
field = "remote_media"
widget = "checkbox"          # pre-checked: the Twitch preset defaults it to true
label = "Show Twitch emotes and badges as images"
help = "Images come from Twitch's own servers, which already see your connection. Untick to show emotes as text. Third-party emote services and image links in chat are configured separately."

[[page]]
title = "Channels"

[[page.fieldset]]

[[page.fieldset.item]]
field = "autojoin"
widget = "channel_list"
```

The contract for `wizard.twitch` starts its draft from the Twitch network preset and declares `network.create`
as the commit action. The preset sets `remote_media = true`, so the checkbox starts ticked but stays the
user's choice. The layout leaves this to the preset rather than forcing it with a hidden `value`. Its fields are `login_mode`, `token`, `remote_media` and `autojoin`, and all four appear
in the layout above. `token` has a conditional constraint: it must be non-empty unless `login_mode` is `anonymous`.
`oauth.device_flow` fills it in, and with `paste_token` the user types it.

## OAuth via the system browser

**P2** (it ships with the Twitch OAuth support).

- The app never embeds a web view. Login always happens in the user's **default browser**.
- **Preferred: device authorization grant** (RFC 8628). The app shows a short code and opens the provider's
  verification page, the user approves there, and the app polls for the token. There is no redirect listener
  and no client secret, so it suits a public desktop app. Twitch offers this flow for public clients (verify
  the current requirements before implementing).
- **Alternative: authorization code + PKCE with a loopback redirect** (RFC 8252) on `127.0.0.1` with a random
  port, for providers that support it.
- Tokens and refresh tokens go to the keyring. Refresh before expiry. Show a clear "log in again" action
  when refresh fails. Revoke the token when the network is deleted, where the provider supports revocation.
- Request the minimum scopes. Moderation scopes are requested only when the user enables those features.

## Scope

- **Use forms for:** preferences, the network editor, per-channel options, setup wizards, and later plugin settings.
- **Not forms:** chat views, the channel browser, the ban-list editor, the DCC transfer list. These are
  bespoke components.
- **Localisation (P2):** labels and help can be given as message ids instead of literal strings.

## Known trade-off

TOML is good for flat-to-moderately nested data, and forms fit within the three-level limit above. If layouts
ever need much deeper nesting, the format choice should be revisited. A node-based format such as KDL keeps
child order naturally. Contracts and validation stay the same whichever format the layout uses.
