# sanirc and sanircd

One repository and one Cargo workspace for two programs that share code:

- **sanirc**, a desktop IRC client with a [GPUI](https://gpui.rs/) user interface.
- **sanircd**, an IRC server (early stage: channels, native services (NickServ, ChanServ, SASL), TLS, a TOML
  config file and the common IRCv3 capabilities work).

Both keep their protocol logic in a sans-IO core that never touches sockets, clocks or runtimes, so it can be
tested on its own.

## Layout

| Folder | Contents |
|---|---|
| `shared/` | Crates used by both client and server, e.g. `sanirc-proto` |
| `client/` | The client's crates |
| `server/` | The server's crates |
| `docs/client/` | Client design docs |
| `docs/server/` | Server design docs, starting with `design.md` |
| `docs/caps/` | Specs of our own custom IRCv3 capabilities, implemented by both sides |
| `docs/releasing.md` | CI, versions (`client-v*` / `server-v*` tags), making a release, what it contains |
| `.github/workflows/` | GitHub Actions (the repo is push-mirrored from Gitea): checks per side, release builds |
| `patches/` | Patched copies of third-party crates, wired in via `[patch.crates-io]` and excluded from the workspace |
| `var/` (not in git) | Local reference material only |

## Design docs

The design docs are the spec.

- **Client:** what the client must do, with priorities (P0–P2). Start at `docs/client/README.md`.

  | Folder | Contents |
  |---|---|
  | `overview/` | Vision, glossary, roadmap (milestones) |
  | `protocol/` | Connection, registration and auth, IRCv3, ISUPPORT and modes, CTCP, DCC, Twitch |
  | `features/` | Buffers, message display, text events, input, commands, keybindings, custom actions, logging, … |
  | `configuration/` | Config storage and file formats, settings, forms |
  | `ui/` | Shared UI components, spacing and text sizes (use them, don't hand-build controls) |
  | `extensibility/` | Plugins and bundled extensions |
  | `decisions/` | Architecture decision records, e.g. the sans-IO core |

- **Server:** scope, architecture and milestones in `docs/server/design.md`.
- **Custom capabilities:** one file per capability in `docs/caps/`. Write the spec there before implementing
  it on either side.

## Code

### Shared: `shared/`

| Crate | Role |
|---|---|
| `sanirc-proto` | Role-neutral IRC message layer: framing, parse and encode, tags, casemapping, ISUPPORT, modes, CTCP, message splitting, formatting codes. No dependencies. Must stay free of client or server assumptions. |

### Client: `client/`

| Crate | Role |
|---|---|
| `sanirc-client` | Sans-IO client state machine (`Connection`): registration, CAP, SASL, throttle, channel and user state, events. |
| `sanirc-net` | Executor-agnostic async driver for a `Connection`: TCP, TLS (rustls with ring, optional client certificate via `ClientCert`), timers. |
| `sanirc-forms` | The form engine: contracts (fields, types, constraints), TOML layouts, validation, drafts. No IRC, files or UI. |
| `sanirc-log` | Writing logs and history on a background thread: chat logs and the raw log (size/daily rotation, gzip, retention), the SQLite history for replay, filesystem-safe names. |
| `sanirc-config` | User configuration files (networks, settings, per-channel options in `channels.toml`, secrets, STS, window and session state): loading, validation, comment-preserving writes, portable mode (`portable.txt` beside the exe), the password stores (OS keyring, encrypted file with argon2id + XChaCha20-Poly1305, plain file) and moving between them, the client certificate library (`certs.toml`; generating with rcgen, generated PEMs kept in the password store, files by path), and the settings forms' contracts and built-in layouts (`forms/`). |
| `sanirc-text` | Rich text for displayed lines: `RichText` and its entities, link and nick detection, text events and templates, the summary of a collapsed run of joins and parts (`runs`). |
| `sanirc-cli` | Headless test client for trying the stack against a real server (`--cert <pem>` sends a client certificate, `--external` logs in with SASL EXTERNAL). |
| `sanirc` | The GPUI desktop app. |

Main modules in the GUI app (`client/sanirc/src/`):

| Module | Contents |
|---|---|
| `workspace.rs` | The main window: layout, IRC event handling, rendering, menus, logging and session restore |
| `network.rs` | One network: its connection, its buffers and the background I/O task |
| `router.rs` | Connection events → buffers, lines, activity and network changes (GPUI-free, unit-tested) |
| `replies.rs` | Matches numerics to the commands the user typed, so replies go where they were typed |
| `replay.rs` | Stored raw history lines → buffer lines (and their chat log text); GPUI-free |
| `settings.rs` | The settings overlay: sections, save/revert, writing config and passwords |
| `passwords.rs` | The password store in use (keyring, encrypted file, plain file): unlocking, the master password, moving passwords between stores, leftovers |
| `certs.rs` | Settings → Certificates: the client certificate library (generate, add a file, copy the fingerprint, rename, delete) |
| `dialog.rs` | Modal dialogs: queued, buttons, masked fields, busy and error states |
| `form.rs` | Renders any form (contract + layout) and edits its draft |
| `ui.rs` | Shared components (buttons, text boxes, fields, fieldsets, banners, …) and the spacing and text-size tokens; spec in `docs/client/ui/components.md` |
| `buffer.rs` | Buffers and lines; runs of join/part/quit lines, collapsed or hidden at render time (the lines stay) |
| `input.rs` | The input line |
| `actions.rs` | App actions and the default key bindings |
| `menu.rs` | Popup menus, used for the menu bar and context menus |
| `selection.rs` | Text selection in the scrollback |
| `scrollbar.rs` | The scrollback's floating scroll bar: thumb geometry (estimated beyond the view), drag, when it shows and fades |
| `theme.rs` | Colours |
| `testbuffer.rs` | `/testbuffer`: sample lines for checking rendering |
| `window_state.rs` | `state/window.toml`: restores the window's placement and pane widths on start, tracks them, saves on quit |

The app icon (a white bunny in a speech bubble on orange) is `client/sanirc/assets/carrot.svg`, rendered
into `carrot.ico`, which `build.rs` embeds into `sanirc.exe` (resource 1, where GPUI looks for the window icon).
`client/sanirc/packaging/` holds the Windows installer script (`sanirc.iss`) and the `portable.txt` shipped
in the portable zips.

### Server: `server/`

| Crate | Role |
|---|---|
| `sanircd-core` | Sans-IO server (`Server`): users and sessions (separate), nicks, channels, the command, rank and mode tables, events rendered per session (`Core::deliver`), the capability registry and CAP negotiation, the module API (`Module` hooks, `Ctx`, pseudo-users, jobs), operators (OPER, KILL, WALLOPS, REHASH through a reloader the binary gives, DIE, channel override, server notices), connect modes and host cloaking (`cloak`, `refresh_host`), host name lookups through the driver, argon2 passwords (`password`), replies, timers. Tested with scripts in `tests/fixtures/*.irc`; load benchmark in `examples/load.rs`. |
| `sanircd-net` | Tokio driver: plaintext and TLS listeners (rustls, ring; PEM certificate files; client certificates requested, any accepted, fingerprint handed to the core), one task per connection (TLS handshake, framing, UTF-8 check, length limits, fakelag, send queue), the core task, jobs on the blocking pool, host name lookups (hickory-resolver, confirmed forward), shutdown. |
| `sanircd-store` | Durable state for services (accounts, registered channels, access lists, bans) and K-lines: SQLite on a writer thread (group commit), a snapshot loaded before listening, confirmed writes called from jobs. |
| `sanircd-services` | Native services as one `Module`: NickServ (REGISTER/IDENTIFY/…, SET CLOAK, CERT ADD/DEL/LIST for client certificate fingerprints, SASL PLAIN and EXTERNAL, the IRCv3 `REGISTER` command, nick protection), ChanServ (REGISTER, ACCESS, SET FOUNDER, DROP; ranks from the access list on join and login; saved topic, modes and bans), passwords hashed with the core's `password` module. Fixtures run through the core's harness (`sanircd-core` feature `testing`). |
| `sanircd-config` | `sanircd.toml`: settings with defaults, strict parsing (unknown keys are errors, with line numbers), MOTD from a file or inline text, paths relative to the file. |
| `sanircd` | The server binary: reads `sanircd.toml` from the working directory (or `--config`; see `sanircd.example.toml`), flags override single settings (`--listen`, `--tls-listen`, `--tls-cert`, `--tls-key`, `--db`, …), logging to stderr (`--log-level`, `$SANIRCD_LOG`, `[log] level`), Ctrl-C shuts down. `--hash-password` makes an `[[oper]]` password hash. |

Run it locally with `cargo run -p sanircd` (settings: copy `sanircd.example.toml` to `sanircd.toml`, which git
ignores, and put a key from `cargo run -p sanircd -- --gen-cloak-key` under `[cloak] key`; without one the
server won't start while cloaked hosts are on) and connect with
`cargo run -p sanirc-cli -- 127.0.0.1 --plain --nick alice --join '#test'`. For TLS on 6697, make a self-signed
certificate where sanircd runs (`openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes
-days 365 -subj /CN=localhost -keyout sanircd-key.pem -out sanircd-cert.pem`) and connect with `--insecure`
(or the network's "Accept invalid TLS certificates" in the GUI).

## Rules

- **Clean room.** Other IRC clients may be used to check which features exist, never as a source of code or
  text. Implement from `docs/` and the public specs ([modern.ircdocs.horse](https://modern.ircdocs.horse/),
  [ircv3.net](https://ircv3.net/specs/)).
- Keep the protocol crates free of IO and UI types. Time is an input.
- A change to a `shared/` crate must keep both client and server building and passing their tests.
- Only commit when asked. Prefix commit subjects with the part they touch when it isn't obvious
  (`client:`, `server:`, `shared:`).

## Building and testing

The developer works in RustRover on Windows. Claude runs in WSL.

- **GUI (`sanirc`)**: builds on native Windows only. From WSL, call the Windows cargo
  (`/mnt/c/Users/chaoz/.cargo/bin/cargo.exe`; `cargo.exe` is not on the WSL `PATH`), e.g.
  `cargo.exe clippy -p sanirc --all-targets -- -D warnings` and `cargo.exe test -p sanirc`. Claude doesn't launch the
  GUI; the developer tests it by hand.
- **Everything else** (shared, server and headless client crates) builds in WSL with a separate target directory,
  so the Windows `target/` isn't clobbered: `CARGO_TARGET_DIR=$HOME/.cache/sanirc-target cargo test -p <crate>`,
  or `cargo test --workspace --exclude sanirc` for all of them (and `cargo clippy … -- -D warnings`).
- **Formatting**: `cargo fmt --all --check`.
- **Lints**: workspace-wide (`unsafe_code = "forbid"`, clippy `all`). Clippy must be clean with `-D warnings`.
