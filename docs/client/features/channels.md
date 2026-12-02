# Channels

## Joining and leaving

| Feature | Priority |
|---|---|
| `/join #a,#b [key1,key2]`. Accept channel names without a prefix by adding `#`. | P0 |
| `/part [#chan] [reason]`. Defaults to the current channel and the global part reason. | P0 |
| `/cycle [#chan]`: part and rejoin immediately, keeping the key | P1 |
| Clear, specific join-failure messages (see [numerics](../protocol/isupport-and-modes.md#numerics-we-handle-explicitly)). Offer to retry with a key. | P1 |
| Accept an invite by clicking it or with a command. Auto-join on invite is optional and off by default. | P2 |
| Remember channel keys learned from `+k` or a successful keyed join, for rejoin | P1 |
| "Add to auto-join" action from a channel buffer | P1 |

## Topic

| Feature | Priority |
|---|---|
| Show the current topic per channel, with formatting | P0 |
| Show who set it and when | P1 |
| `/topic [text]`: show or set. Warn when longer than `TOPICLEN`. | P0 |
| Edit the topic in place. Read-only when `+t` is set and we lack privileges. | P1 |
| Clickable URLs in the topic | P1 |
| Topic history for the session | P2 |

## Channel modes

| Feature | Priority |
|---|---|
| Show the current channel modes, including key and limit | P1 |
| Quick toggles for common modes (t, n, s, i, p, m, l, k), subject to privileges | P2 |
| `/mode` passthrough with smart defaults: `/mode +m` applies to the current channel | P0 |

## User list

| Feature | Priority |
|---|---|
| List the users in the channel with their highest prefix symbol, or all of them with multi-prefix | P0 |
| Sort by rank then name (default), by name only, or reversed | P1 |
| User count, and counts per rank | P1 |
| Away users are visually dimmed (needs away-notify or WHO polling) | P1 |
| Show hostmask, account and real name on hover or in a details view | P1 |
| Optional host column | P2 |
| Icons or colours per rank | P1 |
| Colour nicks with the nick colour | P2 |
| Bot indicator | P2 |
| Select several users for bulk actions | P1 |
| Find or filter users by typing | P1 |
| Double-click opens a query, or runs a configurable action (see [custom-actions](custom-actions.md)) | P1 |
| Context actions per user (see [custom-actions](custom-actions.md)) | P1 |
| Hide the user list globally or per channel | P1 |
| Very large channels (10k+ users) must stay responsive | P1 |
| Optionally run a WHO on join to fill host and away info for channels under N users | P2 |

## Operator actions

Each action needs the right privileges. The client should disable or hide actions that will certainly fail.

| Command | Description | Priority |
|---|---|---|
| `/op`, `/deop` `<nicks…>` | Give or take `+o` | P1 |
| `/hop`, `/dehop` `<nicks…>` | Give or take `+h` (halfop) | P1 |
| `/voice`, `/devoice` `<nicks…>` | Give or take `+v` | P1 |
| `/kick <nick> [reason]` | Kick. **Done** (without a reason, the nick is the reason). | P1 |
| `/ban <nick\|mask> [type]` | Ban. Builds a mask from the nick (see [ban masks](../protocol/isupport-and-modes.md#ban-mask-construction)). **Done**: an argument with `!`, `@` or `*` is a mask; the type is `host`, `domain`, `user-host`, `user-domain` or `nick`, by default `input.ban_type`. | P1 |
| `/unban <mask…>` | Remove bans. **Done** for one mask, or a nick (its mask of the default type). | P1 |
| `/kickban <nick> [reason]` | Ban then kick. **Done.** | P1 |
| `/quiet`, `/unquiet` `<nick\|mask>` | Quiet: `+q` or an extban, depending on the server | P2 |
| `/invite <nick> [#chan]` | Invite | P1 |
| `/mop`, `/mdeop`, `/mhop`, `/mdehop`, `/mvoice`, `/mdevoice` | Mass mode changes, batched per `MODES`. Asks for confirmation. | P2 |
| `/mkick [reason]` | Kick everyone except yourself. Asks for confirmation. | P2 |
| `/wallchops <text>` | Message the channel's ops (`@#chan` via STATUSMSG if supported, otherwise individual notices) | P2 |

## List-mode editor

**P1.** A per-channel view of the **ban (+b)**, **ban exception (+e)**, **invite exception (+I)** and
**quiet (+q)** lists. Exception lists appear only if advertised.

- Columns: mask, set by, set at.
- Refresh, remove selected, add new, copy a mask, and "clear all" with confirmation.
- Removal of several entries is batched per `MODES`.
- The view is read-only when we lack privileges, but it can still be viewed if the server allows it.

## Channel browser (/list)

**P1.**

- Request `LIST` and show the results (channel, users, topic) in a sortable, filterable table.
- Client-side filters: minimum and maximum users, plus a substring or regex over the name and/or topic.
- Use server-side filters (`ELIST` — `>n`, `<n`, masks) when advertised, to avoid downloading huge lists. **P2**
- Results stream in progressively. The view can cancel, keeps the last results per network, and can save them to a file (P2).
- Join from the list. Selecting several rows joins them all.

## Per-channel options

**P1.** These override the global settings for one channel. Stored per (network, channel) and set with
`/chanopt` or the channel's settings view.

| Option | Values |
|---|---|
| Alert: desktop notification | inherit / on / off |
| Alert: sound / beep | inherit / on / off |
| Alert: taskbar flash | inherit / on / off |
| Alert: tray | inherit / on / off |
| Join, part and quit messages ([modes](message-display.md#join-part-and-quit-messages)); in the channel's context menu | inherit / show / collapse / hide |
| Logging | inherit / on / off |
| Restore scrollback from log | inherit / on / off |
| Strip formatting | inherit / on / off |
| Mute (activity never above "events") | on / off (P2) |
| Hide user list | inherit / on / off (P2) |

## Kicks and bans affecting us

- Being kicked shows a prominent event with the kicker and reason. The buffer becomes inactive. **P0**
- Optional auto-rejoin after a kick, with a configurable delay. **P2**
- When banned from rejoining, show it clearly and stop retrying. **P1**
