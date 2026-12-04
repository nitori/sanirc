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
  (see [below](#portable-mode))
- A "open config folder" action. **P1**
- Paths stored in configuration files are relative to the configuration directory, so the directory can
  move (another drive letter, another computer). Absolute paths the user enters are kept as they are. **P1**

The directory is chosen in this order, first match wins:

1. `--config-dir <path>`
2. portable mode: the marker file beside the executable
3. `$SANIRC_CONFIG_DIR`
4. the platform directory from the table above

The marker comes before the environment variable so that a portable copy never picks up the data of an
installed one through a globally set variable.

### Portable mode

The goal: unpack sanirc on a USB stick, plug it into any computer, start chatting. **P2**

- **Marker:** a file named `portable.txt` beside the executable. Its content doesn't matter; the portable
  archives ship it with a sentence explaining that deleting it makes sanirc use the platform directory.
- **Where data goes:** a `data/` folder beside the executable, holding everything the table above lists
  (configuration, state, logs, history). Keeping it out of the program's own folder means an update only
  replaces the program files.
- **Nothing outside the folder:** no platform directory, no OS credential store (passwords default to the
  [encrypted file](#encrypted-file)), no registry entries, no URL handler registration.
- **A folder that can't be written** (read-only media, a protected location, or the program started from inside
  the zip, which runs it from a temporary folder) is an error shown at start, naming the folder. sanirc then runs
  with defaults in memory and writes nothing. It never falls back to the platform directory, which would leave
  the user's data in two places. When the executable sits in the system's temporary folder, the message says to
  extract the archive first.
- **Removable media file systems** (FAT32, exFAT) have no Unix permissions. Restricting a file to its owner
  (mode 0600) is best effort there, and the warning about files readable by others is off in portable mode.
- The Windows and Linux portable archives use the same root folder name, so both can be unpacked into one folder
  and share its `data/`: the same networks, settings and history on both systems.

## Files

The format is **TOML** for everything the user might edit by hand.

| File | Contents | Pri |
|---|---|---|
| `settings.toml` | Global settings (non-defaults only) | P0 |
| `secrets.toml` | Passwords in plain text, when that [password store](#secrets) is chosen (mode 0600) | P1 |
| `secrets.encrypted.toml` | Passwords encrypted with the master password ([format](#encrypted-file)) | P1 |
| `networks.toml` | Network list: servers, identity overrides, login method (no secrets), auto-join, connect commands, flags, network-scope settings | P1 |
| `channels.toml` | Per-channel option overrides, keyed by network + channel ([format](#channel-options)) | P1 |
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
| `certs.toml` | The client certificate library: per entry an `id` (the first 16 hex digits of the fingerprint), `name`, `kind` (`generated` or `file`), `path` (files only) and `fingerprint`. No secrets: a generated certificate's PEM is in the password store (`[cert.<id>] pem` in `secrets.toml`, `<id>/pem` in the keyring); a file stays where it is. Written whole by the Certificates page. **Done.** | P1 |
| `plugins/` | Plugin files and their data dirs | P2 |
| `sounds/` | User sound files | P2 |
| `logs/` | App log; per network a folder with its raw log, chat logs and SQLite history for replay ([logging](../features/logging.md)) | P1 |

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

Passwords and tokens never go in `networks.toml` or `settings.toml`. They live in one of three **password
stores**, chosen on the Passwords page of the settings ([settings](settings.md#passwords)). **P1**

| Store | Where | Default for |
|---|---|---|
| **OS keyring** | Secret Service/KWallet on Linux, Keychain on macOS, Credential Manager on Windows. Entries are keyed by service `sanirc`, user `<network>/<kind>` (network name in lowercase). | installed copies |
| **Encrypted file** | `secrets.encrypted.toml`, unlocked with a master password ([format](#encrypted-file)) | portable copies, and installed copies on systems without a keyring |
| **Plain text** | `secrets.toml` (mode 0600 where the file system supports it), shown with a warning | nobody; for users who want to edit passwords by hand |

- **The choice** is `[secrets] store` in `settings.toml` (`keyring`, `encrypted` or `plain`). When it is unset,
  the default above applies. The first time a password is saved, the default in effect is written to
  `settings.toml`, so the store never changes by itself later (e.g. when a keyring stops being available).
- **Only the active store is read.** Passwords found in another store are [leftovers](#leftovers).
- **The keyring cannot list its entries.** Wherever all passwords are needed (moving, leftovers), the client
  looks up every configured network and every generated client certificate × every kind. Deleting a network
  deletes its passwords.
- An unavailable keyring (no Secret Service running, for example) can't be chosen; the settings say why.
- **Generated client certificates** (PEM: certificate and private key) are stored like passwords, keyed by
  their library id: `[cert.<id>] pem` in `secrets.toml` (and the encrypted file), `<id>/pem` in the keyring.
  A P-256 PEM (about 800 bytes) fits the Windows Credential Manager's limit. They move between stores and
  count as leftovers like passwords; a network with a client certificate waits while the store is locked.
  Certificates added from a file stay in that file (see [connection](../protocol/connection.md#client-certificates)).

### Unlocking

- At start, if the encrypted store is active and its file exists, a [dialog](../features/dialogs.md) asks for the
  master password. Nobody without saved passwords is asked.
- A wrong password keeps the dialog open with an error; each further wrong attempt waits a little longer before
  the next one is checked.
- **Skip** starts the client **locked**. Networks whose login needs a password (by their login method in
  `networks.toml`), with an operator login or with a client certificate don't connect; their server buffer says they are waiting for the passwords to be unlocked,
  and they connect once that happens. Networks without passwords connect as usual. Connecting a waiting network
  by hand asks for the master password.
- The Passwords page unlocks, locks ("Lock now") and changes the master password.
- The first master password is set when the first password is saved to the encrypted store (or on switching to
  it): entered twice, with a note that a forgotten master password can't be recovered (IRC passwords can be reset
  through the network's services).
- The derived key stays in memory while unlocked, wiped when locked or no longer needed; the master password
  itself is not kept. Neither is ever logged.

### Moving between stores

Choosing another store and saving moves the passwords (**P1**):

1. A confirmation names what moves: "N passwords for M networks will be moved from *Keyring* to *Encrypted
   file*." Moving to plain text adds a second, explicit warning that has to be confirmed separately.
2. Leaving a locked encrypted store asks for its master password first. Moving to the encrypted store asks for a
   new master password, twice.
3. Every password is copied to the new store and read back to check it arrived. If anything fails, the copies
   are removed again and nothing else changes.
4. `settings.toml` is saved with the new store.
5. Only then are the passwords deleted from the old store (an emptied `secrets.toml` or
   `secrets.encrypted.toml` is removed). A crash between steps leaves copies in both stores; the setting
   decides which is used, and the next start offers to clean up the leftovers.

### Leftovers

At start (after unlocking, if the encrypted store is active), passwords in a store other than the active one are
reported in a dialog: entries in `secrets.toml`, keyring entries for configured networks (only if a keyring is
available), or a `secrets.encrypted.toml` while that store isn't active. The choices are **Move in** (asking for
the master password of an encrypted file), **Delete** and **Later** (asked again next start). This also covers
passwords typed into `secrets.toml` by hand while another store is active.

### Encrypted file

`secrets.encrypted.toml` is itself TOML, so it is read with the same parser as every other file; only standard
building blocks are used: **argon2id** turns the master password into a key, **XChaCha20-Poly1305** encrypts the
data and detects any change to it. **P1**

```toml
# sanirc passwords, encrypted with the master password.
version = 1
kdf = "argon2id"
m_cost = 65536   # KiB
t_cost = 3
p_cost = 1
salt = "<base64, 16 bytes>"
cipher = "xchacha20poly1305"
nonce = "<base64, 24 bytes>"
data = "<base64>"
```

- The plaintext of `data` is a document in the schema of `secrets.toml`.
- The header fields (version, kdf, costs, salt, cipher) are the authenticated associated data: changing any of
  them makes decryption fail, so nobody can weaken the parameters unnoticed.
- The key is derived once per unlock. Every write encrypts again with a fresh random nonce and replaces the file
  atomically. The salt changes only with the master password.
- A wrong password and a damaged file can't be told apart: both report "Wrong master password, or the file is
  damaged".

## Channel options

`channels.toml` holds the [per-channel options](../features/channels.md#per-channel-options) that differ from
the network's and global settings, one table per channel. **P1**

```toml
version = 1

[[channel]]
network = "libera"    # the name in networks.toml
channel = "#rust"
joinpart = "hide"     # display.joinpart for this channel
```

- Channel names are compared with the network's casemapping, network names without regard to ASCII case.
- Setting an option back to "as set for the network" removes its key, and an entry left without options goes
  away.
- Renaming a network in the settings renames it here too; deleting a network removes its entries.
- Ad-hoc `/server` connections have no name, so they have no channel options.

## Import and export

- Export and import the whole configuration, excluding secrets, as an archive. **P2**
- Import the network list, ignore list and notify list from HexChat-format config files. **P2**
