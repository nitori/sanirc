# IRCv3 Support

## Capability negotiation

**P0.**

- Use `CAP LS 302`, and handle multi-line `LS` replies marked with `*`.
- Request only capabilities we implement. Requests may be batched into several `CAP REQ` lines when long.
- Handle `ACK` and `NAK`. A `NAK` rejects the whole request line, so retry the remaining caps individually.
- **cap-notify (P1):** handle `CAP NEW` (request newly offered caps we want) and `CAP DEL` (disable features
  immediately).
- Expose the enabled capability set per connection to the UI, `/cap`-style diagnostics and plugins.
- Emit events for capability list, request, acknowledgement and deletion.

## Message tags

**P0.**

- Parse tags with correct unescaping (`\:` `\s` `\\` `\r` `\n`), and escape them when sending.
- Unknown tags are preserved on the message object so plugins can read them.
- Client-only tags (`+` prefix) are sent with `TAGMSG` when there is no text, e.g. typing notifications.
- Respect a server's `CLIENTTAGDENY` ISUPPORT token. **P2**

## Supported capabilities

### Core (expected on modern networks)

| Capability | Priority | What we do with it |
|---|---|---|
| `sasl` | P0 | See [registration-and-auth](registration-and-auth.md). |
| `multi-prefix` | P1 | Track every status prefix a user has in a channel, not just the highest. |
| `server-time` | P1 | Use the `time` tag as the line timestamp. This is essential for bouncer playback. A setting allows ignoring it. |
| `message-tags` | P1 | Enables client tags (`+typing`, `+reply`, …) and `msgid`. |
| `echo-message` | P1 | Our messages show at once, as pending, and wait for the server's echo. The echo confirms the line, which takes the server's time and place in the order (see [message-display](../features/message-display.md#own-messages-and-the-echo)). It doesn't add a second line. Matched by label with `labeled-response`, otherwise by target, kind and text, oldest first. Done. |
| `away-notify` | P1 | Update other users' away status live. No need to poll with WHO. |
| `account-notify` | P1 | Track the services account per user. |
| `extended-join` | P1 | Read the account and real name from JOIN. |
| `account-tag` | P1 | Attach the sender's account to each message. Allows ignoring or highlighting by account. Requested; the tag keeps users' accounts known (ignoring and highlighting by account are still to come). |
| `userhost-in-names` | P1 | Full hostmasks from NAMES, which avoids a WHO on join. |
| `chghost` | P1 | Update a user's user@host without a fake QUIT/JOIN. |
| `setname` | P2 | Track real-name changes, and allow `/setname`. Done: changes show in the channels and query shared with the user. |
| `invite-notify` | P2 | Show invites to other users in channels where we have privileges. Done: in that channel's buffer; an invite to us shows in the current buffer as a highlight, with the channel as a link to join. |
| `cap-notify` | P1 | See above. |
| `sts` | P1 | See [connection](connection.md#strict-transport-security-sts). |
| `standard-replies` | P1 | Render `FAIL`, `WARN` and `NOTE` with their command and code context. |
| `extended-monitor` | P2 | Receive away/account/chghost updates for monitored nicks. |
| `batch` | P1 | Group related messages. Needed by `chathistory` and netsplit/netjoin batches, which can then collapse into one line. |
| `labeled-response` | P2 | Correlate our commands with their replies. Our messages are labeled, so their echo or refusal (an error, or `ACK` without an echo) is matched exactly. Commands the user types are labeled too (`sanirc-r<id>`), and their replies, including every line of a labeled batch, go to the buffer they were typed in. Without the cap, replies are matched by kind as before. Done. |

### Client tags

| Tag | Priority | Use |
|---|---|---|
| `msgid` (server tag) | P1 | A stable message identity, needed for replies, reactions and dedupe. |
| `+typing` | P2 | Send and display typing state (`active` / `paused` / `done`), rate-limited, with a privacy toggle to disable sending. Done (see [input](../features/input.md#typing-indicators)). |
| `+draft/reply` / `+reply` | P2 | Reply to a specific message and show reply context. A `/reply <msgid> <text>` command. |
| `+draft/react` | P2 | Show reactions. Sending them is P2. |

### Newer drafts (beyond the reference baseline)

| Capability | Priority | Notes |
|---|---|---|
| `draft/chathistory` | P2 | Fetch backlog on join or scroll-up. Dedupe against local logs using `msgid`/`time`. |
| `draft/multiline` | P2 | Send and receive multi-line messages as one unit. |
| `draft/read-marker` | P2 | Sync the read position across clients. It drives the marker line. |
| `draft/channel-rename` | P2 | Rename the buffer in place. |
| `draft/no-implicit-names` | P2 | Skip NAMES for huge channels if we can't display them anyway. |
| `draft/account-registration` | — | Out of scope for now. |
| `bot` mode (ISUPPORT `BOT`) | P2 | Mark bots in the user list and in WHOIS. |
| WHOX (ISUPPORT `WHOX`) | P1 | Use `WHO #chan %tcnuhraf,<token>` to get accounts and away status efficiently. |
| `MONITOR` (ISUPPORT) | P1 | See [presence](../features/presence.md). |

### Vendor-specific

| Capability | Priority | Notes |
|---|---|---|
| `znc.in/server-time-iso`, `znc.in/server-time` | P2 | The legacy server-time names some bouncers use. |
| `znc.in/self-message`, `znc.in/playback` | P2 | Bouncer conveniences. |
| `solanum.chat/identify-msg` | P2 | Flag messages from identified users. |
| `twitch.tv/*` | P1 | See [twitch.md](twitch.md). |

## Behavioural rules

- Never require a capability. Every feature must degrade gracefully when its cap is missing.
- When `echo-message` is not available, display our own messages locally and immediately, as confirmed.
- When `server-time` is not available, use the local receive time.
- Lines with a `time` tag well in the past (playback) must not trigger desktop notifications or sounds, though
  they still count toward activity. Make this configurable. **P1**
