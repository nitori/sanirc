# Logging

Everything is written in sanirc's directory, next to the configuration (`docs/client/configuration/storage.md`;
`<data>` below), off the UI thread,
buffered and flushed every second and on exit:

```
<data>/logs/sanirc_rCURRENT.log                     app log (diagnostics)
<data>/logs/<network>/raw.log                       raw protocol log
<data>/logs/<network>/history.sqlite                history, for replay
<data>/logs/<network>/channels/<target>/chat.log    chat log per channel or query
```

`<network>` is the name in `networks.toml` (the host for ad-hoc connections); `<target>` the channel or
nick, case-folded with the casemapping. Everything of a network is in its folder, so renaming the
network in the settings renames that folder (open files are closed first). If the new name has a
folder already, nothing moves or is overwritten: the network keeps logging where it did, and that
folder name is stored as `log_folder` in its `networks.toml` entry. A later rename that can move the
folder removes it again. A history in the old location (`<data>/history/<network>.sqlite`) is moved
into the network's folder when it's first needed. Names are made filesystem-safe by percent-encoding characters
that aren't allowed (and `%` itself), so different channels never share a file. Logging is on by default,
can be turned off globally (`log.*`) and per network (`log = false` in `networks.toml`).

## Chat logs

**P1.**

- One readable file per conversation, by its **protocol target**, wherever its lines were shown: a notice
  from bob shown in `#chan` goes to `bob`'s log.
- Contents: messages, actions and notices (also your own), and in channels joins, parts, kicks, quits,
  nick changes, topic and mode changes. Not: command replies, CTCP, server notices, anything only in the
  server buffer.
- Format: `[2026-11-29 14:03:12] <bob> hello`, `* bob waves`, `-bob- notice`, `--> carol (c@host) joined
  #chan`; local time (`server-time` when available), formatting codes stripped.
- A query that follows a nick change doesn't move its log: nicks get reused, so the new nick has its own
  folder. The change is written to both: "nickA is now known as nickB" in nickA's log, "nickB was
  previously known as nickA" in nickB's.
- Rotation by size (`log.chat_max_size`): the current file stays plain text; the full one is renamed with
  its date and gzipped. Rotated parts and history older than `log.chat_keep_days` are deleted (0, the
  default: keep everything).
- Secrets (`IDENTIFY`, `PASS`, `AUTHENTICATE`) are redacted before anything is written.
- Logs are never written for ignored content. **P1** (once ignores exist)
- Per-channel overrides, timestamp format option, keeping formatting codes. **P2**

## Scrollback restore

**P1.**

- The **history** stores the raw IRC line of every chat log line (redacted), per conversation, in SQLite.
  When a channel or query buffer opens, its last `display.replay_lines` lines are parsed again and shown
  like live lines (current templates and theme), followed by an "End of history" line. Replayed lines
  raise no activity or highlights.
- With `buffers.restore_session` (default off; each network can override it with `restore_session` in
  `networks.toml`), the channels and queries open at the last exit are reopened (`state/session.toml`)
  and replayed when their network opens; the channels are rejoined when it connects.
- Optionally strip colours from replayed lines. **P2**
- With `draft/chathistory` (P2), merge server history with local replay and remove duplicates by `msgid` or timestamp.

## Raw protocol log

**P1.**

- `raw.log` per network (`log.raw`, default on): every line sent and received, as
  `2026-11-29T14:03:12.345+01:00 < :line`, secrets redacted. A new file each day or at
  `log.raw_max_size`; old ones gzipped and deleted after `log.raw_keep_days` (0: never). **P1**
- sanirc's own notes, marked `*`, record every connection step, so retries and failed attempts (which
  have no protocol lines) show up too: `Connecting to host:port (TLS), reconnect attempt 3`,
  `Connected to <ip>:<port>`, `Connection failed: …`, `Disconnected: …`, `Reconnecting in 300 s
  (attempt 4)`, `Reconnect cancelled`. The same steps go to the app log. **P1**
- A per-connection view of raw IRC lines sent and received, with direction and timestamp, kept in memory
  with a limit.
- Secrets in `PASS`, `AUTHENTICATE` and NickServ `IDENTIFY` lines are redacted.
- Save to a file, clear, pause.
- Optional filter by command or text. **P2**

## URL log

**P2.** See [URL list](search-and-urls.md#url-list).

## App log

**P1.** `logs/sanirc_rCURRENT.log` (rotated files: `sanirc_r<date>_<time>.log.gz`): diagnostics of the
app itself (connection steps as in the raw log, config and file errors, panics with a
backtrace), never chat content or secrets. Level from `$SANIRC_LOG` (default `info`); warnings also to
stderr. Rotated daily or at 5 MB, the last seven gzipped files kept.

## Log viewer

**P2.** Browse logs by network, channel and date, with search, without leaving the client.
