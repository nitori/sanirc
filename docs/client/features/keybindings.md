# Keybindings

## Model

**P1.** The defaults themselves are **P0**.

A keybinding is: **key chord** (modifiers + key) → **action** + up to two **arguments**.

- Modifiers: Ctrl, Alt, Shift, Super, plus a platform-neutral **Primary** that means Cmd on macOS and Ctrl
  elsewhere. Defaults are written in terms of Primary.
- Multiple bindings may map to the same action. One chord maps to one action, and conflicts are rejected
  in the editor with a clear message.
- Bindings can be scoped to the input line, the buffer view, or global. The defaults are global.
- Users can rebind, add, remove and reset bindings. Stored in the config (see [storage](../configuration/storage.md)).

## Actions

| Action | Arguments | Description |
|---|---|---|
| Run command | command text (escape sequences like `\n` allowed for several commands) | Runs as if typed in the input |
| Switch buffer | index, name, `network/name`, `next`, `prev`, or `activity`; "relative" flag | `activity` jumps to the most important unread buffer (see [buffers](buffers.md#activity-levels)) |
| Insert text | text | Insert at the cursor |
| Set input | text | Replace the input contents |
| Scroll | `page-up`, `page-down`, `line-up`, `line-down`, `top`, `bottom` | Scroll the buffer view |
| History previous / next | — | Input history |
| Complete | "reverse" flag | Tab completion |
| Apply replace list | — | See [input](input.md#replace-list) |
| Move buffer left / right | — | Reorder within its group |
| Move connection group up / down | — | Reorder groups |
| Push to history | — | Save the input to history without sending |
| Reset marker / jump to marker | — | See [marker line](message-display.md#marker-line) |
| Find / find next / find previous | — | Buffer search |
| Reopen closed buffer | — | |
| Toggle away | — | |
| App action | name | Network list, new connection, close buffer, quit, toggle user list, toggle fullscreen, toggle menu, preferences, copy selection, help, … |
| Insert formatting | `bold`, `italic`, `underline`, `strike`, `mono`, `colour`, `reverse`, `reset` | |

Plugins can register named actions that can be bound like built-ins. **P2**

## Default bindings

| Chord | Action |
|---|---|
| Enter | Send |
| Shift+Enter | Newline in input |
| Tab / Shift+Tab | Complete / complete reverse |
| Up / Down | History previous / next |
| Primary+PageUp / Primary+PageDown | Previous / next buffer |
| Alt+1 … Alt+9, Alt+0 | Switch to buffer 1–10 |
| Alt+Left / Alt+Right | Previous / next buffer |
| Alt+A | Jump to the most important unread buffer |
| Primary+Shift+PageUp / PageDown | Move buffer left / right |
| PageUp / PageDown | Scroll buffer by a page |
| Shift+PageUp / Shift+PageDown | Scroll by a line |
| Primary+Home / Primary+End | Scroll to top / bottom |
| Primary+F, F3, Shift+F3 | Find, find next, find previous |
| Primary+M | Reset marker line |
| Primary+Shift+M | Jump to marker line |
| Primary+W | Close buffer |
| Primary+Shift+T | Reopen closed buffer |
| Primary+B / I / U | Insert bold / italic / underline |
| Primary+K | Insert colour code (opens the colour picker if present) |
| Primary+O | Insert formatting reset |
| Primary+L | Clear buffer |
| Primary+N | New server connection |
| Primary+S | Open network list |
| Primary+, | Preferences |
| Primary+Q | Quit (can be disabled, optionally with confirmation) |
| F9 / Primary+H | Toggle menu bar / toggle user list |
| F11 | Toggle fullscreen |
