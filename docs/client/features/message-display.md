# Message Display

How chat lines are rendered in a buffer. Visual styling such as fonts, spacing and themes belongs to the future
UI docs. This document covers the **functional** requirements.

## Line model

Every displayed line has:

- a **timestamp** (from `server-time`, or the local receive time)
- a **left column**, usually the nick, or a symbol like `*`, `-->`, `<--` for events
- a **body** of formatted text
- metadata: the event type, sender hostmask and account, `msgid`, tags, and a highlight flag

These are kept separately so that the UI can align columns, plugins can inspect lines, and copy/search can
choose what to include. **P0**

## IRC formatting codes

Render these, or strip them when configured. **P0** unless noted.

| Code | Byte | Effect |
|---|---|---|
| Bold | `0x02` | Toggle bold |
| Italic | `0x1D` | Toggle italic |
| Underline | `0x1F` | Toggle underline |
| Strikethrough | `0x1E` | Toggle strikethrough (P1) |
| Monospace | `0x11` | Toggle monospace (P1) |
| Colour | `0x03` | `\x03FG[,BG]` with colours 0–98. A bare `\x03` resets colour. |
| Hex colour | `0x04` | `\x04RRGGBB[,RRGGBB]` (P2) |
| Reverse | `0x16` | Swap foreground and background |
| Reset | `0x0F` | Clear all formatting |

Rules:
- Colour numbers 0–15 come from the theme palette. Numbers 16–98 are the standardised extended colours. 99 means "default".
- Malformed sequences (e.g. `\x03` followed by three digits) are parsed the way most clients do: at most 2 digits.
- **Strip options (P1):** strip formatting from messages, from topics, and from replayed scrollback, as three separate settings.
- **Hidden text (P2).** Event templates can mark text as hidden: present when copied, but not drawn.

## Nick colouring

- Assign each nick a colour from a configurable palette, using a stable hash of the casemapped nick. **P1**
- Exclude colours that clash with the background. Own nick has its own colour. **P1**
- Option to colour nicks in the user list as well. **P2**
- Option to colour nick mentions inside message bodies. **P2**

## Timestamps

- On or off. The format is user-configurable (strftime-style), default `%H:%M`. **P0**
- When the date changes between consecutive lines, insert a date separator line. **P1**
- Lines from playback (an old `server-time`) show their real time. Optionally show the full date for lines not from today. **P1**

## Event noise control

| Feature | Priority |
|---|---|
| Show, collapse or hide join, part, quit and nick change lines (see [below](#join-part-and-quit-messages)) | P1 |
| **Smart filter**: show join/part/quit only for users who spoke in the last *N* minutes, as their own lines in a collapsed run | P2 |
| Hide hostmasks in join/part/quit lines | P1 |
| Collapse netsplits and netjoins (from `batch` or heuristics) into one summary line, like a run below | P2 |
| Show raw modes instead of human-readable mode events | P1 |
| Show/hide server MOTD | P1 |
| Show/hide wallops | P2 |

## Join, part and quit messages

**P1.** One setting, `display.joinpart`, decides how these lines appear:

| Mode | Shows |
|---|---|
| Show | Every line |
| **Collapse** (default) | Each run of them as one summary line that can be expanded |
| Hide | None of them |

It is set globally (Settings → Messages), and can be overridden per network (the network editor, "As set under
Messages" by default) and per channel (the channel's context menu, "As set for the network" by default). Queries
and ad-hoc `/server` connections follow the network or global setting.

- **A run** is two or more consecutive join, part, quit and nick change lines of other users, with no other line
  between them. Kicks, our own join or nick change, messages and every other line end a run. A single such line
  is shown as it is.
- **The summary line** shows the time of the run's first line, a chevron in the nick column (`▸`, or `▾` when
  expanded), and who did what, grouped and in this order: joined, left, quit, joined and left, rejoined (left
  and came back), and nick changes (`old → new`). People are followed through nick changes. Each group names
  up to 6 people, then "and N more"; groups are separated by ` · `:
  `alice, bob joined · carol left · dave quit · eve → eve2`
- **Expanding.** Clicking the summary line shows the run's lines below it; clicking again hides them. This is
  per run, kept while the buffer is open, and forgotten on restart.
- **A live run.** While a run is the last thing in the buffer, new events join it: the summary updates instead
  of new lines appearing.
- **Marker and activity.** A collapsed run that contains the first unseen line shows the marker above its
  summary. Hidden lines (mode Hide) don't count as activity and don't place the marker.
- **Copying** a selection leaves out the lines that aren't shown; the summary line itself isn't selectable.
- **Display only.** Chat logs and the history get every line, whatever the mode. History replayed into a buffer
  collapses the same way, and changing the mode applies to the lines already there.

## Marker line

**P1.**

- When new lines arrive in a buffer that isn't currently visible (another buffer is focused, the window is
  unfocused, or the view is scrolled up), a marker line is placed before the first unseen line.
- The marker stays put until the user resets it, either with a shortcut or automatically when the buffer is
  viewed and scrolled to the bottom (setting).
- A shortcut jumps to the marker.
- With `draft/read-marker` (P2), the marker syncs with the server.

## Scrollback

- A per-buffer maximum line count (default e.g. 10,000). The oldest lines are discarded first. **P0**
- `/clear` clears the current buffer. `/clear all` clears every buffer. `/clear -N` removes the last N lines. `/clear history` clears input history. **P1**
- When opening a channel or query buffer, restore the last *N* lines from the log on disk, visually
  distinguished as replay (see [logging](logging.md)). **P1**
- Smooth scrolling and "scroll to bottom on new message only when already at bottom". **P0**
- **Scroll bar (P1).** It floats over the right edge of the scrollback, inside the lines' right padding, so it
  takes no width from the lines.
  - It appears only while the view scrolls (mouse wheel, scrolling keys), while the mouse is over the right edge
    and while the thumb is dragged. It fades out a second after the last of these ends.
  - The thumb's length is the visible part's share of the whole scrollback, but at least 32 px. Lines that
    haven't been laid out yet count as one line each, so the length is an estimate.
  - Dragging the thumb scrolls. A click beside the thumb moves it under the mouse, and dragging can go on from
    there. Dragging it to the bottom follows new lines again.
  - There's nothing to show while all lines fit.

## Selection and copy

- Copy the selected text. Options decide whether copies include timestamps and nicks, and whether formatting codes are kept or stripped. **P0**
- Auto-copy on selection, i.e. the X11 primary selection, as an option. **P2**
- Copy a single message, or its link, from a context action. **P2**

## Special content

| Feature | Priority |
|---|---|
| Clickable URLs, channels and nicks (see [search-and-urls](search-and-urls.md)) | P1 |
| Emoji render in colour, with font fallback for missing glyphs | P1 |
| Correct rendering of RTL and mixed-direction text | P2 |
| Inline image previews on demand (see [search-and-urls](search-and-urls.md#inline-media)) | P2 |
| Reply context: show a quoted snippet of the parent message | P2 |
| Typing indicator per buffer | P2 |
| Own messages pending server echo (with `echo-message`): see below | P1 |

## Own messages and the echo

With `echo-message`, the server sends each of our messages back once it has relayed it. The client doesn't
wait for that before showing the message:

- **Shown at once.** The message appears as soon as it is typed and looks like any other line.
- **Late.** If the echo hasn't come 3 seconds after the line was actually sent (time spent in the flood
  throttle doesn't count), the line is dimmed. A late echo still confirms it.
- **Refused.** The server answered with an error instead (e.g. `404` in a moderated channel, matched by
  label), or with `ACK` and no echo. The line turns red, and the server's error is shown as usual.
- **Unconfirmed.** No answer after 60 seconds, or the connection dropped: the line stays dimmed.
- **Order.** Lines waiting for their echo stay at the bottom of the buffer. Messages from others that arrive
  meanwhile go above them, since the server relayed those first. A confirmed line takes its place above the
  ones still waiting. So when two people write at the same time, both end up seeing the server's order.
- **Logs.** A message is written to the chat log and history once confirmed, from the echo (with the
  server's time and `msgid`). An unconfirmed one is logged when it's given up. A refused one isn't logged.

Done (P1).

## Separators and alignment

- Nicks are right-aligned in a fixed-width column. Wrapped lines indent to the body column. The maximum
  column width is configurable, and longer nicks are truncated. **P1**
- The column width can be changed by dragging the border between nicks and messages (double-click resets
  it), like the widths of the buffer list and the user list. All three are kept in `state/window.toml`. **P1**
- Option for no alignment (compact mode). **P1**
- Thin or thick separator between the nick column and the body is a theming concern (UI docs).
