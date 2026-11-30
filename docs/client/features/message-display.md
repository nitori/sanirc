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
| Hide join/part/quit messages globally, overridable per channel | P1 |
| **Smart filter**: show join/part/quit only for users who spoke in the last *N* minutes | P2 |
| Hide nick changes | P2 |
| Hide hostmasks in join/part/quit lines | P1 |
| Collapse netsplits and netjoins (from `batch` or heuristics) into one summary line | P2 |
| Collapse runs of consecutive joins/parts into one line | P2 |
| Show raw modes instead of human-readable mode events | P1 |
| Show/hide server MOTD | P1 |
| Show/hide wallops | P2 |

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
| Own messages pending server echo (with `echo-message`) are shown dimmed until confirmed | P2 |

## Separators and alignment

- Nicks are right-aligned in a fixed-width column. Wrapped lines indent to the body column. The maximum
  column width is configurable, and longer nicks are truncated. **P1**
- The column width can be changed by dragging the border between nicks and messages (double-click resets
  it), like the widths of the buffer list and the user list. All three are kept in `state/window.toml`. **P1**
- Option for no alignment (compact mode). **P1**
- Thin or thick separator between the nick column and the body is a theming concern (UI docs).
