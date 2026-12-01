# Ignore and Flood Protection

## Ignore rules

**P1.**

An ignore rule is a **mask** plus a set of **types** and **options**.

- **Mask:** a `nick!user@host` wildcard pattern (`*`, `?`). A bare nick is expanded to `nick!*@*`.
  An account rule (`$a:account`) is P2, for use with `account-tag`.
- **Types** (any combination):

| Type | Ignores |
|---|---|
| `private` | Private messages and actions |
| `channel` | Channel messages and actions |
| `notice` | Notices |
| `ctcp` | CTCP requests (other than ACTION) |
| `dcc` | DCC offers |
| `invite` | Invites |
| `all` | All of the above |

- **Exception rule (unignore):** a rule that exempts a mask from broader rules, e.g. ignore `*!*@*.isp.net` except `friend!*@*`.
- **Options:**
  - `temporary`: not saved, removed on restart. Expiry after a duration is P2.
  - `quiet`: don't print a confirmation when the rule is added.

### Behaviour

- Matching uses the connection's casemapping on the nick part.
- Ignored content is dropped before it reaches buffers, alerts, logs and plugins. Plugins can opt in to
  see ignored events. **P2**
- Joins, parts, quits and nick changes from ignored users are still processed for state, so the user list
  stays correct. Displaying them is optional (setting, default: show). **P1**
- When we ignore someone we have an open query with, keep the buffer and stop adding to it.
- Optional "hide but count": show "N messages from ignored users hidden" with a reveal action. **P2**

### Management

- `/ignore <mask> [types…] [temporary] [quiet]` adds or updates a rule. With no types, it uses `all`.
- `/unignore <mask>` removes a rule. `/ignore` with no arguments lists the rules.
- An ignore list view with the mask, types (as toggles), creation time and a comment. Add, edit, remove. **P1**
- "Ignore" context action on a nick, which uses the configured ban-mask style to build the mask. **P1**

### Server-side ignore

**P2.** Where the server supports caller-ID (`+g`/`ACCEPT`) or `SILENCE`, offer them as a stronger,
server-enforced option for private messages.

## Incoming flood protection

| Feature | Priority |
|---|---|
| **CTCP flood:** more than *N* CTCPs in *T* seconds (default 5 / 30 s) → stop answering CTCPs for a cooldown and warn once. Done (see [CTCP](../protocol/ctcp.md#safety)). | P1 |
| **Private message flood:** more than *N* private messages from different nicks in *T* seconds → stop auto-opening query buffers temporarily and route them to the server buffer, with a warning | P2 |
| **Invite flood:** rate-limit invite notifications | P2 |
| **Notification flood:** see [highlights](highlights-and-alerts.md#suppression-rules) | P1 |

## Outgoing flood protection

See [connection — outgoing rate limiting](../protocol/connection.md#outgoing-rate-limiting-flood-protection).
