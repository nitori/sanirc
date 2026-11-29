# Storage

## Locations

**P0.** Use the platform's conventional directories:

| Platform | Directory (configuration, state, logs, history) |
|---|---|
| Linux / BSD | `$XDG_CONFIG_HOME/sanirc` (`~/.config/sanirc`) |
| macOS | `~/Library/Application Support/sanirc` |
| Windows | `%APPDATA%\sanirc` |

Everything lives in one directory, so it's easy to find, back up and move.

- A `--config-dir <path>` command-line override (or `$SANIRC_CONFIG_DIR`). **P1**
- **Portable mode:** if a marker file sits next to the executable, keep everything beside it. **P2**
- A "open config folder" action. **P1**

## Files

The format is **TOML** for everything the user might edit by hand.

| File | Contents | Pri |
|---|---|---|
| `settings.toml` | Global settings (non-defaults only) | P0 |
| `networks.toml` | Network list: servers, identity overrides, login method (no secrets), auto-join, connect commands, flags, network-scope settings | P1 |
| `channels.toml` | Per-channel option overrides, keyed by network + channel | P1 |
| `keybindings.toml` | Custom bindings (only differences from defaults) | P1 |
| `aliases.toml` | User commands | P1 |
| `actions.toml` | Nick actions, buttons, buffer actions, user menu, URL handlers, startup commands | P1 |
| `ignore.toml` | Ignore rules | P1 |
| `notify.toml` | Notify list | P1 |
| `replace.toml` | Replace list | P2 |
| `ctcp.toml` | Custom CTCP replies | P2 |
| `events.toml` | Text event template overrides and per-event sounds | P1 |
| `palette.toml` | Colour overrides (or part of a theme file) | P1 |
| `state/sts.toml` | STS policy cache (host → port, expiry). Machine-managed. | P1 |
| `state/media-allowlist.toml` | Domains allowed for inline media | P2 |
| `state/window.toml` | `[window]`: main window placement (normal bounds, windowed/maximized/fullscreen, minimized, display), fitted to the displays connected on start. `[layout]`: widths of the buffer list, user list and nick column, set by dragging their borders. Written on exit. Machine-managed. | P1 |
| `state/session.toml` | Channels and queries open at exit, per network; reopened (channels rejoined) with their history when `buffers.restore_session` is on for that network. Written on exit. Machine-managed. | P1 |
| `state/session.toml` (more) | Buffer order, drafts | P2 |
| `forms/<id>.toml` | Optional overrides of built-in [form layouts](forms.md). Delete one to restore the default. Broken overrides are moved aside as `*.bak-<timestamp>` on "restore default". | P2 |
| `certs/<network>.pem` | Client certificates and keys (mode 0600) | P1 |
| `plugins/` | Plugin files and their data dirs | P2 |
| `sounds/` | User sound files | P2 |
| `logs/` | App log, raw logs, chat logs ([logging](../features/logging.md)) | P1 |
| `history/` | Per-network SQLite history used for replay | P1 |

## Write semantics

- **Atomic writes:** write to a temporary file in the same directory, fsync, then rename. Never leave a
  half-written config behind. **P0**
- Save soon after a change (debounced) and on exit. **P0**
- Preserve comments and unknown keys in user-edited files where possible, by using a format-preserving
  TOML editor. **P2**
- Every file has a `version` field. Migrations upgrade old versions on load and keep a backup of the
  previous file (`*.bak`). **P1**
- A file that fails to parse is **not** overwritten. Report the error with file, line and column, then fall back
  to defaults for that file in memory only. **P0**
- Detect external edits and offer to reload. **P2**

## Secrets

- Passwords and tokens go in the OS credential store: Secret Service/KWallet on Linux, Keychain on macOS,
  Credential Manager on Windows. They are keyed by `sanirc/<network>/<kind>`. **P1**
- Config files refer to secrets by reference, never by value. **P1**
- If no credential store is available, the user picks between (**P1**):
  - store in a separate `secrets.toml` with mode 0600 and a prominent warning, or
  - prompt at every connect.
- Client private keys are stored as files with restrictive permissions. Keyring storage is P2.

## Import and export

- Export and import the whole configuration, excluding secrets, as an archive. **P2**
- Import the network list, ignore list and notify list from HexChat/ZoiteChat-format config files. **P2**
