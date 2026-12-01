# Input

## The input line

| Feature | Priority |
|---|---|
| Single-line input that grows to show wrapped text | P0 |
| Enter sends. A modifier+Enter inserts a newline (multi-line draft) | P1 |
| Lines starting with the command character (default `/`, configurable) are commands. A doubled character (`//text`) sends literal text. | P0 |
| Text without a command goes to the current buffer's target. In the server buffer, show a hint. | P0 |
| A per-buffer unsent draft is preserved when switching buffers | P1 |
| Shows the own nick next to the input. Clicking it changes the nick. Optionally shows own channel status and user modes (user modes: shown in the [status strip](#the-status-strip) instead). | P1 |
| Live length indicator when nearing the server's message limit; it shows how many messages the text will split into | P2 |

## Editing keys

Every text field (the input line and the settings forms) edits the same way, as in most inputs: **P0**

| Keys | Action |
|---|---|
| Left / Right, Shift+Left / Right | Move / select by character |
| Ctrl+Left / Right, Ctrl+Shift+Left / Right | Move / select by word (whitespace skipped, punctuation runs are words); Alt on macOS |
| Home / End, Shift+Home / End | Move / select to the start / end of the **current line**: in a single-line field the whole text; in a multi-line text area (none yet) only that line |
| Ctrl+Backspace / Delete | Delete the word before / after the cursor (Alt on macOS) |
| Primary+A, Primary+C / X / V | Select all, copy, cut, paste |

In password fields, word movement treats the text as one word, so it doesn't reveal where spaces are.

## Multi-line paste

**P1.**

- Pasting text with *N* lines, above a threshold (default 3), asks for confirmation. The choices are
  send as *N* messages, join into one line, or cancel. With `draft/multiline` (P2), there is also
  "send as one multi-line message".
- Large pastes are sent through the throttled send queue (see [connection](../protocol/connection.md#outgoing-rate-limiting-flood-protection)).
- Pasted lines that start with `/` are **not** executed as commands unless the user explicitly chooses to.

## History

| Feature | Priority |
|---|---|
| Up/Down cycles through previously sent lines | P0 |
| History is per buffer, or global (setting) | P1 |
| Store a line in history without sending it (shortcut) | P2 |
| Search history incrementally (Ctrl+R style) | P2 |
| Persist history across restarts (optional, size-limited) | P2 |
| History never records lines containing obvious secrets (`/msg NickServ IDENTIFY`, `/pass`, …) | P1 |

## Completion

**P0** for nicks. The rest is P1.

- **Nicks:** Tab completes the nick prefix before the cursor using the current channel's user list.
  - Sort candidates by most recent activity (who spoke last) or alphabetically (setting).
  - Pressing Tab repeatedly cycles through candidates. Shift+Tab cycles backwards.
  - At the start of a line, add a suffix (default `: `, configurable). Mid-line, add a space.
  - Casemapping-aware matching. Leading non-alphanumeric characters (`[`, `_`) can be skipped.
- **Commands:** `/jo<Tab>` completes built-in, user-defined and plugin commands.
- **Channels:** `#ru<Tab>` completes from joined channels and recent channel names.
- **Settings:** `/set net.<Tab>` completes setting keys.
- **Emoji shortcodes:** `:smi<Tab>` completes emoji (P2).
- **Show candidates:** when a completion is ambiguous after *N* presses, show the candidates (setting).
- **Auto-complete** while typing, with a popup of suggestions after *N* characters (P2).

## Formatting input

| Feature | Priority |
|---|---|
| Shortcuts insert formatting codes: bold, italic, underline, strikethrough, colour, reverse, reset | P1 |
| A colour picker inserts `\x03NN` | P2 |
| Optional interpretation of `%B`, `%C04`, `%U`-style escapes in typed text (off by default) | P2 |
| Optional `%nnn` (ASCII code) interpretation (off by default) | — |
| A character map / special character picker | P2 |
| Emoji picker with search, recent emoji and skin-tone preference | P2 |

## Replace list

**P2.** A user-defined list of `word → replacement` substitutions, applied when a word is completed by space
or punctuation, e.g. `teh → the` or `:shrug: → ¯\_(ツ)_/¯`. It can be toggled, and there is a shortcut to apply
it to the last word.

## Spell checking

**P2.**

- Underline misspelt words. Suggestions appear in a context action.
- Several languages at once (a list of locale codes). Use the OS spell checker where available.
- Never flag nicks from the current channel, command names or URLs.
- "Add to dictionary" and "ignore for this session".

## Typing notifications

**P2.**

- Send `+typing=active` while composing, `paused` after a few seconds idle, and `done` when the input is cleared or sent.
  Rate-limit to at most one update per 3 seconds.
- A privacy setting disables sending. Display is controlled separately.
- Show "alice is typing…" in the buffer, with entries timing out on their own.
- **Done.** `active` is sent at most every 3 s while typing in a channel or query (not for commands), `paused`
  after 5 s without an edit, and `done` when the line is sent, emptied or left for another buffer.
  - Received ones show on the left of the status strip below the header ("bob is typing…", "bob and carol are
    typing…", "bob, carol and 3 others are typing…"). An entry lapses after 6 s and ends on `paused`, `done`,
    or when the person speaks or quits.

## The status strip

**Done.** A thin line below the header, always there for every buffer of a network (so nothing moves when
someone starts typing):

- **Left:** who is typing (channels and queries, `display.show_typing`).
- **Right:** our user modes and host while connected, e.g. `+ix · lmrr4gf3.example.net`. The host is known
  from registration on (`001`, `900`, `396`, CHGHOST), the modes from `221` and MODE lines.
- Clicking the right part opens the mode toggles ("Hide my host (+x)" where the server has `x`, "Invisible
  (+i)") and "Copy host". The same toggles are in the Server menu and the server buffer's context menu.
  - Two settings in Settings → Messages: `input.send_typing` and `display.show_typing`.
  - `/typing` isn't there.

## Replies

**P2.** With `msgid` support, the user can pick a message to reply to. The input then shows the reply context and
sends `+draft/reply=<msgid>`. Escape cancels the reply.

## Away auto-unmark

**P2.** Optionally clear our away status automatically when the user sends a message (see [presence](presence.md)).
