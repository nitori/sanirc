# Custom Actions

The user can define commands that run from various places. They all share the
[user command](commands.md#user-commands) syntax plus context-specific substitution codes. How each
entry point looks belongs to the UI docs. These are the functional capabilities.

## Context codes

Available in addition to the user-command codes:

| Code | Meaning |
|---|---|
| `%s` | The selected nick (the first one, if several are selected) |
| `%a` | All selected nicks, separated by spaces |
| `%h` | The selected nick's `user@host` |
| `%u` | The selected nick's account |
| `%c` | The current channel |
| `%n` | Own nick |
| `%e` | The network |
| `%t` | Time/date |
| `%m` | Machine info (optional, P2) |
| `%U` | The URL (URL handlers only) |

If a nick action acts on several selected nicks and the expansion doesn't use `%a`, it runs once per nick. **P1**

## Nick actions

**P1.** Shown on right-click of a nick in the user list or in chat.

- An ordered tree of entries. Each entry is an **action** (label + command), a **submenu**, a **separator**,
  or a **toggle** (label + "on" command + "off" command).
- Entries can be conditional: only when we have op, only in channels, or only when the target is on the notify list. **P2**
- Shipped defaults: Open query, WHOIS, Mention (insert nick), Copy nick / hostmask, Add to notify list,
  Ignore, CTCP (submenu: Version, Ping, Time), DCC (submenu: Send file, Chat), Operator (submenu: Op,
  Deop, Voice, Devoice, Kick, Ban, Kickban, Quiet).
  - **Done so far** (built in, not yet configurable): Operator (Op, Deop, Voice, Devoice, Kick) and next to it
    Ban, listing every kind of mask for the nick as it would be sent, once to ban and once to kick and ban.
- The **double-click action** on a nick is configurable separately. Default: open a query. **P1**

## Quick action buttons

**P2.** A small, user-configurable set of labelled buttons, e.g. beside the user list in channels and in query
buffers, that run commands with the same codes. Defaults for channels: Op, Deop, Voice, Kick, Ban. Defaults for
queries: WHOIS, Send file, Chat, Ping, Ignore.

## Buffer actions

**P2.** Extra user entries appended to a buffer's context actions (e.g. right-click on the buffer in the
buffer list), with `%c` for the buffer's target.

## User menu

**P2.** A top-level menu of arbitrary user actions, organised as a tree like nick actions. Plugins can add entries
too (see [plugins](../extensibility/plugins.md#ui-integration)).

## URL handlers

**P2.** Extra context actions on detected links, e.g. "Open in mpv" → `/exec mpv %U`, or "Archive" → `/url
https://web.archive.org/save/%U`. A handler can also be an external program invocation, `!program %U`, run
without a shell, with arguments split safely.

## Startup commands

**P1.** A list of commands run once at application start, before auto-connect, e.g. loading
plugins, `/set` tweaks, or opening specific connections.

## Connect commands

These are per network. See [networks](networks.md) and [registration](../protocol/registration-and-auth.md#post-registration).

## Custom CTCP replies

See [ctcp](../protocol/ctcp.md#custom-replies).
