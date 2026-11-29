# sanirc

A desktop IRC client written in Rust, with a [GPUI](https://gpui.rs/) user interface. The protocol logic is a
sans-IO core that never touches sockets, clocks or runtimes, so it can be tested on its own.

## Where to find what

### Design docs: `docs/`

The design docs are the spec: what the client must do, with priorities (P0–P2). Start at `docs/README.md`.

| Folder | Contents |
|---|---|
| `overview/` | Vision, glossary, roadmap (milestones) |
| `protocol/` | Connection, registration and auth, IRCv3, ISUPPORT and modes, CTCP, DCC, Twitch |
| `features/` | Buffers, message display, text events, input, commands, keybindings, custom actions, logging, … |
| `configuration/` | Config storage and file formats, settings, forms |
| `extensibility/` | Plugins and bundled extensions |
| `decisions/` | Architecture decision records, e.g. the sans-IO core |

### Code: `crates/` (a Cargo workspace)

| Crate | Role |
|---|---|
| `sanirc-proto` | Role-neutral IRC message layer: framing, parse and encode, tags, casemapping, ISUPPORT, modes, CTCP, message splitting, formatting codes. No dependencies. |
| `sanirc-client` | Sans-IO client state machine (`Connection`): registration, CAP, SASL, throttle, channel and user state, events. |
| `sanirc-net` | Executor-agnostic async driver for a `Connection`: TCP, TLS (rustls with ring), timers. |
| `sanirc-forms` | The form engine: contracts (fields, types, constraints), TOML layouts, validation, drafts. No IRC, files or UI. |
| `sanirc-log` | Writing logs and history on a background thread: chat logs and the raw log (size/daily rotation, gzip, retention), the SQLite history for replay, filesystem-safe names. |
| `sanirc-config` | User configuration files (networks, settings, secrets, STS, window and session state): loading, validation, comment-preserving writes, the OS keyring, and the settings forms' contracts and built-in layouts (`forms/`). |
| `sanirc-text` | Rich text for displayed lines: `RichText` and its entities, link and nick detection, text events and templates. |
| `sanirc-cli` | Headless test client for trying the stack against a real server. |
| `sanirc` | The GPUI desktop app. |

Main modules in the GUI app (`crates/sanirc/src/`):

| Module | Contents |
|---|---|
| `workspace.rs` | The main window: layout, IRC event handling, rendering, menus, logging and session restore |
| `network.rs` | One network: its connection, its buffers and the background I/O task |
| `router.rs` | Connection events → buffers, lines, activity and network changes (GPUI-free, unit-tested) |
| `replies.rs` | Matches numerics to the commands the user typed, so replies go where they were typed |
| `replay.rs` | Stored raw history lines → buffer lines (and their chat log text); GPUI-free |
| `settings.rs` | The settings overlay: sections, save/revert, writing config and passwords |
| `form.rs` | Renders any form (contract + layout) and edits its draft |
| `buffer.rs` | Buffers and lines |
| `input.rs` | The input line |
| `actions.rs` | App actions and the default key bindings |
| `menu.rs` | Popup menus, used for the menu bar and context menus |
| `selection.rs` | Text selection in the scrollback |
| `theme.rs` | Colours |
| `testbuffer.rs` | `/testbuffer`: sample lines for checking rendering |
| `window_state.rs` | `state/window.toml`: restores the window's placement and pane widths on start, tracks them, saves on quit |

### `var/` (not in git)

Local reference material only, e.g. `var/zoitechat`.

## Rules

- **Clean room.** `var/zoitechat` may be used to check which features exist, never as a source of code or
  text. Implement from `docs/` and the public specs ([modern.ircdocs.horse](https://modern.ircdocs.horse/),
  [ircv3.net](https://ircv3.net/specs/)).
- Keep the protocol crates free of IO and UI types. Time is an input.
- Only commit when asked.

## Building and testing

The developer works in RustRover on Windows. Claude runs in WSL.

- **GUI (`sanirc`)**: builds on native Windows only. From WSL, call `cargo.exe`, e.g.
  `cargo.exe clippy -p sanirc --all-targets -- -D warnings` and `cargo.exe test -p sanirc`. Claude doesn't launch the
  GUI; the developer tests it by hand.
- **Headless crates**: build in WSL with a separate target directory, so the Windows `target/` isn't clobbered:
  `CARGO_TARGET_DIR=$HOME/.cache/sanirc-target cargo test -p <crate>` (and `cargo clippy … -- -D warnings`).
- **Formatting**: `cargo fmt --all --check`.
- **Lints**: workspace-wide (`unsafe_code = "forbid"`, clippy `all`). Clippy must be clean with `-D warnings`.
