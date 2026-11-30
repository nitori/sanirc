# Highlights and Alerts

## What counts as a highlight

**P0** for the own nick. The rest is P1.

| Trigger | Notes |
|---|---|
| Own current nick | Whole-word, casemapping-insensitive match. |
| Extra highlight words | A user list of words or wildcard patterns (`*sanirc*`). Matched as whole words unless they contain wildcards. |
| Regex highlight patterns | P2 |
| Highlight nicks | Any message *from* these nicks counts as a highlight (e.g. a friend or a bot you care about). |
| No-highlight nicks | Messages from these nicks never highlight (e.g. bots that repeat your nick). |
| Highlight by account | With `account-tag`, rules can target accounts instead of nicks. P2 |
| Private messages | Count as highlight-level for activity and alerts. Configured separately below. |

Formatting codes are stripped before matching. A highlighted line is visually distinguished (colour, mark)
and raises the buffer to the *Highlight* activity level.

## Mentions view

**P2.** A global list of recent highlights across all buffers, with jump-to-message. It is cleared when the
user reviews it.

## Alert methods

| Method | Priority | Description |
|---|---|---|
| Desktop notification | P1 | A native OS notification. Clicking it focuses the window and switches to the buffer. |
| Sound | P2 | Play a configurable sound file, or the system beep. Configurable per event type (see [text events](text-events.md#per-event-options)). |
| Taskbar / dock attention | P1 | Flash the taskbar entry or bounce the dock icon. |
| Tray / menubar icon | P2 | Change the tray icon state or show a badge. Optional: minimise or close to the tray. |
| Unread badge | P2 | Dock/taskbar badge with the number of highlights. |

## Alert matrix

**P1.** Alerts are configured per **event class** and **method**:

|  | Notification | Sound | Taskbar | Tray |
|---|:-:|:-:|:-:|:-:|
| Channel message | off | off | off | off |
| Private message | on | off | on | on |
| Highlight | on | off | on | on |

The values shown are the defaults. Each cell can be overridden per channel
(see [per-channel options](channels.md#per-channel-options)).

## Suppression rules

| Rule | Priority |
|---|---|
| Don't alert for the buffer currently focused while the window is focused | P1 |
| Optionally suppress all alerts while the window is focused | P1 |
| Suppress alerts while we are away (setting) | P2 |
| Don't alert for playback / old `server-time` lines | P1 |
| Don't alert for our own messages (including echo-message echoes) | P0 |
| Don't alert for ignored users | P0 |
| Rate-limit notifications per buffer (e.g. merge bursts into one notification) | P1 |
| "Do not disturb" toggle that pauses all alerts | P2 |

## Notification content

- The title shows the network, buffer and nick. The body shows the message with formatting stripped, truncated to a reasonable length. **P1**
- A privacy option shows "New message from alice" without the content. **P2**
- Optional inline reply from the notification, where the OS supports it. **P2**
