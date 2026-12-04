# Settings

## Model

**P0.** The full catalogue grows with the features.

### Scopes and precedence

Settings resolve from the most specific scope to the least specific:

1. **Channel / query** (per network + target): only keys marked *(chan)* below.
2. **Network**: only keys marked *(net)*.
3. **Global**: user configuration.
4. **Built-in default.**

Any scope can "inherit" (be unset). The settings UI and `/set` show where an effective value comes from.

### Rules

- Settings have a **typed schema**: bool, int with a range, string, enum, list, duration, path, colour.
  Invalid values are rejected with a message, never silently coerced.
- Changes take effect immediately wherever feasible. Settings that need a restart or reconnect say so.
- Keys are dotted and hierarchical (`irc.nick`, `alerts.highlight.notify`).
- `/set` supports wildcards for listing, `-on/-off/-toggle` for booleans, and `/unset` to reset.
  `/chanopt` sets channel-scope values.
- Every setting has a one-line description, shown in `/set` output and the UI.
- Plugins can register their own namespaced settings (`plugin.<name>.*`).
- The settings UI is built from [forms](forms.md): per-form contracts in code bind form fields to these keys,
  and TOML layouts describe how the forms look.

## Catalogue

Grouped by area. "Pri" is the priority of supporting the setting. Defaults are indicative.

### Identity
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `irc.nick` *(net)* | string | OS user name | Primary nick | P0 |
| `irc.alt_nicks` *(net)* | list | `[nick_, nick__]` | Alternative nicks | P1 |
| `irc.username` *(net)* | string | OS user name | Ident/username | P0 |
| `irc.realname` *(net)* | string | OS full name or nick | Real name | P0 |
| `irc.quit_reason` *(net)* | string | client name | Default QUIT reason | P1 |
| `irc.part_reason` *(net)* | string | empty | Default PART reason | P1 |
| `irc.away_reason` | string | "Away" | Default away reason | P1 |
| `user_modes` *(net, networks.toml)* | string | empty | User modes set on connect, e.g. `+iw` or `-x` (replaces the planned `usermode_invisible` / `usermode_wallops`). Done. | P2 |
| `connect_commands` *(net, networks.toml)* | list | empty | Commands run on connect, before the auto-join. Done. | P1 |

### Network and connection
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `net.reconnect` | bool | true | Auto-reconnect on disconnect | P1 |
| `net.reconnect_on_fail` | bool | true | Also retry when the initial connect fails | P1 |
| `net.reconnect_delay` | duration | 10 s | Delay before reconnecting | P1 |
| `net.rejoin_on_reconnect` | bool | true | Rejoin channels after reconnect | P1 |
| `net.auto_rejoin_on_kick` | bool | false | Rejoin after being kicked | P2 |
| `net.ping_timeout` | duration | 120 s | Disconnect after this long without data | P0 |
| `net.lag_check_interval` | duration | 30 s | Lag measurement interval | P1 |
| `net.keepalive.idle`/`interval`/`count` | int | OS default | TCP keepalive tuning | P2 |
| `net.throttle` *(net)* | bool | true | Rate-limit outgoing lines | P1 |
| `net.bind_host` | string | empty | Local address to bind | P2 |
| `net.encoding_fallback` *(net)* | enum | windows-1252 | Decoding fallback for invalid UTF-8 | P1 |
| `net.join_delay` | duration | 3 s | Max wait for NickServ before auto-join | P1 |
| `net.cap.server_time` | bool | true | Use server-time timestamps | P1 |
| `net.sasl_failure` *(net)* | enum | continue | `continue` or `disconnect` on SASL failure | P1 |
| `net.identd.enabled` | bool | false | Built-in ident server | P2 |
| `net.identd.port` | int | 113 | Ident port | P2 |

### Proxy
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `proxy.type` | enum | none | none / socks4 / socks5 / http / system | P2 |
| `proxy.host`, `proxy.port` | string, int | — | Proxy endpoint | P2 |
| `proxy.auth`, `proxy.user` | bool, string | false | Proxy authentication (password in the [password store](storage.md#secrets)) | P2 |
| `proxy.scope` | enum | all | all / irc / dcc | P2 |

### Display
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `display.timestamps` | bool | true | Show timestamps | P0 |
| `display.timestamp_format` | string | `%H:%M` | strftime format | P0 |
| `display.date_separators` | bool | true | Insert day-change lines | P1 |
| `display.scrollback_lines` *(chan)* | int | 10000 | Max lines kept per buffer | P0 |
| `display.replay_lines` *(chan)* | int | 1000 | Lines restored from history on open (0: off) | P1 |
| `display.strip.messages` *(chan)* | bool | false | Strip formatting from messages | P1 |
| `display.strip.topic` | bool | false | Strip formatting from topics | P1 |
| `display.strip.replay` | bool | true | Strip formatting from replayed lines | P1 |
| `display.nick_colors` | bool | true | Colour nicks | P1 |
| `display.nick_column_max` | int | 16 | Max nick column width (chars) | P1 |
| `display.align_nicks` | bool | true | Right-align nicks in a column | P1 |
| `display.joinpart` *(net)* *(chan)* | enum | collapse | Join, part, quit and nick change lines: show / collapse (runs into one line) / hide ([details](../features/message-display.md#join-part-and-quit-messages)) | P1 |
| `display.smart_filter_minutes` *(chan)* | int | 0 (off) | Show join/part only for recent speakers | P2 |
| `display.hide_join_hostmask` | bool | false | Hide hostmasks in join/part | P1 |
| `display.raw_modes` | bool | false | Show raw mode strings | P1 |
| `display.skip_motd` | bool | false | Don't print the MOTD | P1 |
| `display.show_wallops` | bool | false | Print wallops | P2 |
| `display.marker_line` | bool | true | Show the marker line | P1 |
| `display.marker_auto_reset` | bool | true | Reset the marker when the buffer is viewed | P1 |
| `display.away_reply_once` | bool | true | Show each user's away reply only once | P1 |
| `display.reply_target` | enum | current | Where replies to typed commands (WHOIS, WHO, TIME, CTCP replies, …) go: current (the buffer the command was typed in) / server | P1 |
| `display.notice_target` | enum | smart | Where notices from users go: smart / current / server (dedicated: P2) | P1 |
| `display.server_notice_target` | enum | server | server / dedicated (in Settings → Messages; done) | P2 |

### Buffers
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `buffers.open_query_on_message` | bool | true | Auto-open queries on PM | P1 |
| `buffers.focus_new` | enum | user-initiated | When new buffers take focus | P1 |
| `buffers.sort` | enum | open-order | open-order / alphabetical / manual | P1 |
| `buffers.close_confirm` | bool | true | Confirm closing a server buffer with channels | P1 |
| `buffers.restore_session` *(net)* | bool | false | Reopen (and rejoin) the channels and queries open at the last exit | P1 |

### Input and completion
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `input.command_char` | char | `/` | Command prefix | P1 |
| `input.history_scope` | enum | per-buffer | per-buffer / global | P1 |
| `input.history_persist` | bool | false | Keep history across restarts | P2 |
| `input.paste_confirm_lines` | int | 3 | Confirm pastes above N lines | P1 |
| `input.ban_type` | enum | host | Mask `/ban <nick>`, `/kickban` and `/unban <nick>` build: host / domain / user-host / user-domain / nick (Settings → Messages). Done. | P1 |
| `completion.suffix` | string | `: ` | Appended after a nick at line start | P0 |
| `completion.sort` | enum | recent | recent / alphabetical | P1 |
| `completion.show_list_after` | int | 2 | Show candidates after N tabs | P2 |
| `input.spellcheck` | bool | true | Spell checking | P2 |
| `input.spellcheck_langs` | list | system | Dictionaries | P2 |
| `input.replace_list` | bool | false | Apply the replace list | P2 |
| `input.interpret_percent_codes` | bool | false | Interpret `%B`-style codes | P2 |
| `input.send_typing` | bool | true | Send typing notifications (Settings → Messages; done) | P2 |
| `display.show_typing` | bool | true | Show who is typing below the header (Settings → Messages; done) | P2 |
| `input.emoji_skin_tone` | enum | none | Default skin tone | P2 |

### Highlights and alerts
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `highlight.words` | list | `[]` | Extra highlight words/patterns | P1 |
| `highlight.nicks` | list | `[]` | Nicks whose messages always highlight | P1 |
| `highlight.ignore_nicks` | list | `[]` | Nicks that never highlight | P1 |
| `alerts.<class>.<method>` *(chan)* | bool | see [matrix](../features/highlights-and-alerts.md#alert-matrix) | class ∈ channel/private/highlight, method ∈ notify/sound/taskbar/tray | P1 |
| `alerts.suppress_when_focused` | bool | false | No alerts while the window is focused | P1 |
| `alerts.suppress_when_away` | bool | false | No alerts while away | P2 |
| `alerts.show_content` | bool | true | Include message text in notifications | P2 |
| `tray.enabled` | bool | false | Show a tray icon | P2 |
| `tray.close_to_tray`, `tray.minimize_to_tray` | bool | false | Tray behaviour | P2 |

### Away and notify
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `away.all_networks` | bool | true | /away applies to all connections | P1 |
| `away.auto_unmark_on_send` | bool | false | Clear away when sending | P2 |
| `away.idle_minutes` | int | 0 (off) | Auto-away after idle | P2 |
| `away.track_others` | bool | true | Poll WHO for away status without away-notify | P2 |
| `away.track_max_users` | int | 300 | Don't poll channels larger than this | P2 |
| `notify.poll_interval` | duration | 30 s | ISON polling interval | P1 |
| `notify.whois_on_online` | bool | false | WHOIS when a friend comes online | P2 |

### Logging
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `log.enabled` *(chan)* | bool | true | Write chat logs and history (global only so far) | P1 |
| `log.queries` | bool | true | Log queries | P1 |
| `log.chat_max_size` | int (MB) | 10 | Start a new chat log file; the full one is gzipped | P1 |
| `log.chat_keep_days` | int | 0 (keep) | Delete chat log parts and history older than this | P1 |
| `log.raw` | bool | true | Write the raw protocol log | P1 |
| `log.raw_max_size` | int (MB) | 10 | Start a new raw log file (also daily) | P1 |
| `log.raw_keep_days` | int | 30 | Delete rotated raw logs older than this; 0 keeps them | P1 |
| `log` *(net, `networks.toml`)* | bool | true | Write any logs for this network | P1 |
| `log_folder` *(net, `networks.toml`)* | string | the network name | Name the logs and history are filed under; set by sanirc when a rename couldn't move them | P1 |
| `log.timestamp_format` | string | `%Y-%m-%d %H:%M:%S` | Log timestamp format | P2 |
| `log.strip_formatting` | bool | true | Strip formatting in logs | P2 |
| `log.urls` | bool | false | Log URLs to a file | P2 |
| `log.raw_buffer_lines` | int | 5000 | Raw log lines kept in memory | P1 |

### Links and media
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `urls.open_modifier` | enum | none | Modifier needed to open links | P1 |
| `urls.list_limit` | int | 500 | URLs kept in the URL list | P2 |
| `media.remote` *(net)* | bool | false (Twitch preset: true) | Allow remote media on this network (emotes, badges, previews) | P1 |
| `media.inline_images` | enum | click | off / click / auto-allowlisted, for user-posted image links | P2 |
| `media.max_bytes` | int | 16 MiB | Max download size | P2 |

### Flood and privacy
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `flood.ctcp_count` / `flood.ctcp_seconds` | int | 5 / 30 | CTCP flood threshold (Settings → Privacy; done) | P1 |
| `flood.msg_count` / `flood.msg_seconds` | int | 5 / 30 | PM flood threshold | P2 |
| `ctcp.version_reply` | enum | full | full ("sanirc 0.1 (Windows)") / minimal ("sanirc") / none (Settings → Privacy; done) | P1 |
| `ctcp.time_reply` | bool | false | Answer CTCP TIME (Settings → Privacy; done) | P2 |

### Passwords
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `secrets.store` | enum | see below | keyring / encrypted / plain: where passwords are kept ([storage](storage.md#secrets)). Unset: `encrypted` in portable mode, else `keyring` when the system has one, else `encrypted`; written on the first saved password. | P1 |

The **Passwords** page (Settings → General → Passwords) shows:

- the three stores as a choice, each with its state: available or why not (the keyring), locked or unlocked and
  how many passwords it holds (the active one);
- a warning under plain text, and the note that a forgotten master password can't be recovered under the
  encrypted file;
- for the encrypted store: **Unlock** (while locked), **Lock now** and **Change master password**.

Saving with another store selected [moves the passwords](storage.md#moving-between-stores), with confirmations.
While the encrypted store is locked, network pages show a strip with an **Unlock** button, their password fields
say "locked", and saving a password change asks for the master password first.

### Certificates

The **Certificates** page (Settings → General → Certificates) manages the client certificate library
(`certs.toml`), which networks pick from on their Login tab. It is a list with buttons, not a form, and saves
as it goes; see [connection](../protocol/connection.md#client-certificates). **P1, done.**

### DCC
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `dcc.download_dir` | path | OS downloads | Where files go | P2 |
| `dcc.completed_dir` | path | empty | Move here when done | P2 |
| `dcc.accept_files` / `dcc.accept_chats` | enum | ask | ask / accept / reject | P2 |
| `dcc.prefix_nick` | bool | false | Prefix saved files with the nick | P2 |
| `dcc.port_range` | string | empty (any) | e.g. `5000-5010` | P2 |
| `dcc.external_ip` | string | empty | Manual external IP | P2 |
| `dcc.ip_from_server` | bool | true | Detect the external IP via the server | P2 |
| `dcc.max_send_cps` / `dcc.max_recv_cps` | int | 0 | Per-transfer limits (0 = unlimited) | P2 |
| `dcc.global_max_send_cps` / `dcc.global_max_recv_cps` | int | 0 | Global limits | P2 |
| `dcc.offer_timeout` / `dcc.stall_timeout` | duration | 180 s / 60 s | Timeouts | P2 |
| `dcc.auto_resume` | bool | true | Resume partial files | P2 |
| `dcc.fill_spaces` | bool | true | Replace spaces in sent filenames | P2 |

### Plugins
| Key | Type | Default | Description | Pri |
|---|---|---|---|---|
| `plugins.autoload` | bool | true | Load plugins from the plugins dir at start | P2 |
| `plugins.exec_enabled` | bool | false | Allow `/exec` | P2 |

### Appearance

Fonts, themes, colour palettes, layout and window geometry are defined in the future UI documents.
The colour **palette** (16 base + 83 extended IRC colours) is a setting group of its own, so that themes can
override it.
