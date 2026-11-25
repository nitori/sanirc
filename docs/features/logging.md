# Logging

## Chat logs

**P1.**

- Write each channel and query buffer's lines to a plain-text file on disk.
- Enabled globally (default on), with per-channel overrides (see [per-channel options](channels.md#per-channel-options)).
  Logging of queries can be toggled separately.
- **Path template**, configurable, with placeholders for network, channel/nick, and strftime date parts.
  Default: `{network}/{channel}/%Y-%m-%d.log`. Daily rotation follows from putting the date in the
  template.
  - Channel and nick names are sanitised for the filesystem: case-folded using the casemapping, with
    illegal characters replaced. Different channels must never collapse onto the same file.
- **Timestamp in logs:** on or off, with its own format (default ISO-8601 with seconds and zone).
  Uses `server-time` when available.
- Formatting codes are stripped by default. There is an option to keep them.
- Log lines use the same text event templates, minus formatting, or a fixed machine-friendly format (setting).
- Session start and end markers.
- Writes are buffered and flushed regularly and on exit. A crash should lose at most a few seconds.
- Logs are never written for ignored content. Secrets (`IDENTIFY`, `PASS`) are never logged.

## Scrollback restore

**P1.**

- When a channel or query buffer opens, read the last *N* lines (configurable, 0 disables it) from its log
  and display them as replay. Replay lines are visually distinguished and stop before a separator line
  marking "now".
- Optionally strip colours from replayed lines.
- With `draft/chathistory` (P2), merge server history with local replay and remove duplicates by `msgid` or timestamp.

## Raw protocol log

**P1.**

- A per-connection view of raw IRC lines sent and received, with direction and timestamp, kept in memory
  with a limit.
- Secrets in `PASS`, `AUTHENTICATE` and NickServ `IDENTIFY` lines are redacted.
- Save to a file, clear, pause.
- Optional filter by command or text. **P2**

## URL log

**P2.** See [URL list](search-and-urls.md#url-list).

## Log viewer

**P2.** Browse logs by network, channel and date, with search, without leaving the client.
