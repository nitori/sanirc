# Buffers

A **buffer** is a scrollback plus (usually) an input target. Buffers are grouped by connection.

## Buffer kinds

| Kind | Priority | Created when | Input goes to |
|---|---|---|---|
| Server | P0 | A connection starts | Raw commands only. Plain text gives a hint ("not in a channel"). |
| Channel | P0 | We JOIN a channel | The channel |
| Query | P0 | We `/query` or `/msg` someone, or receive a private message (setting) | The nick |
| DCC chat | P2 | A DCC chat is established | The DCC connection |
| Notices | P2 | Notice routing is set to "dedicated buffer" | — |
| Server notices | P2 | Server-notice routing is set to "dedicated buffer" (done: a per-network "server notices" buffer, made on the first notice) | — |
| Plugin buffers | P2 | A plugin creates a buffer | The plugin handles input |

## Lifecycle

- **Channel buffers.** When we part or are kicked, the buffer stays open in an *inactive* state (greyed out,
  no user list) until closed. Rejoining reuses it. Closing an active channel buffer parts the channel. **P0**
- **Query buffers.** They follow the remote user's nick changes and stay open when the user quits. **P0**
- Auto-open a query on an incoming private message (default on). If off, the message is shown in the
  current or server buffer. **P1**
- Closing the server buffer disconnects (with confirmation if channels are open) and closes the
  connection's buffers. **P0**
- Disconnected buffers remain readable, and reconnecting reuses them. **P0**
- Reopen the most recently closed buffer (shortcut). Rejoin it if it was a channel. **P2**
- Rename a buffer's display name locally (`/settab`). **P2**
- `/close` closes the current buffer. `/close -queries` closes all query buffers. **P1**

## Activity levels

Each buffer tracks unseen activity. The UI shows the highest level since the buffer was last viewed: **P0**

1. **None**
2. **Events**: joins, parts, mode changes and other non-chat lines
3. **Messages**: someone said something
4. **Highlight**: a mention or keyword match (see [highlights](highlights-and-alerts.md)). Private messages count as highlight-level.

Also:
- Unread message and highlight counts per buffer. **P1**
- A "jump to the most important activity" action: queries first, then highlights, then messages, then events. **P1**
- Per-buffer "mute": activity is still tracked, but it never rises above *Events* and doesn't alert. **P2**

## Ordering and grouping

- Buffers are grouped under their connection's server buffer. **P0**
- Within a group, order by open time, alphabetically, or manually (drag or move-left/right shortcuts). Channels before queries is an option. **P1**
- New buffers can open in the background or take focus (setting). Joining with `/join` always takes focus, and auto-join never does. **P1**
- The order is remembered across restarts for auto-join channels. **P2**

## Routing rules

The client must decide where each incoming line goes.

### Private messages
Send them to the query buffer for that nick, creating it if allowed.

### Notices
Notices to a channel (also `@#chan`) go to that channel. Notices from the server, and any notice before
registration, go to the server buffer. Notices from users follow `display.notice_target`, with these
modes: **P1**
- **Smart** (default):
  1. the query buffer with that nick, if open;
  2. else the current buffer, if it's on the same connection and it's a channel the sender is in;
  3. else the most recently active channel shared with the sender;
  4. else the current buffer, if it's on the same connection;
  5. else the server buffer.
- **Current**: always the current buffer, if it's on the same connection.
- **Server**: always the server buffer.
- **Dedicated**: a "notices" buffer per connection. **P2**

Services notices (NickServ, ChanServ) should use smart routing by default. A ChanServ reply about `#foo` should
land in `#foo` if it is open. **P2**

### Numerics and command replies
- Replies to commands the user typed (WHOIS, WHOWAS, WHO, NAMES, MOTD, LUSERS, LIST, LINKS, STATS, INFO,
  ADMIN, HELP, INVITE, TIME, VERSION, USERHOST, ISON, AWAY, OPER, ban/exception/invite lists) go to the
  buffer the command was typed in, or to the server buffer (`display.reply_target`). Without
  `labeled-response`, each such command is remembered with its buffer and numerics are matched to it by
  kind, in order, until its end numeric (or an error naming the command); a command without any reply
  for 30 seconds is forgotten. Replies the server sends on its own (the MOTD on connect, the names on
  join) stay in the server buffer. CTCP replies follow the same setting. **P1**
- When `labeled-response` is available, replies go to the buffer that issued the command. **P2**, done.
- Error numerics for a channel (e.g. a 474 ban on join) go to that channel's buffer if it exists, otherwise the current buffer. **P1**

## Per-buffer state

Each buffer keeps:
- scrollback (with a configurable maximum line count)
- an unsent input draft (**P1**)
- the marker line position (**P1**)
- the scroll position
- activity
- topic, modes and user list (channels)
- typing indicators (P2)

## Multiple windows

- Detach a buffer, or a whole connection, into its own window. **P2**
- Optional split view showing two buffers side by side. **P2**
