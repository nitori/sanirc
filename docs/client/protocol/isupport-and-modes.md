# ISUPPORT, Casemapping, Modes and Numerics

## ISUPPORT (005)

Parse every `005` token. Keep unknown tokens available to plugins. Tokens we act on:

| Token | Priority | Use |
|---|---|---|
| `CASEMAPPING` | P0 | Nick and channel equality (see below). |
| `CHANTYPES` | P0 | Decide whether a target is a channel. The default is `#&`. |
| `PREFIX` | P0 | Map status modes to symbols and rank them (`(qaohv)~&@%+`). |
| `CHANMODES` | P0 | Classify channel modes into types A (list), B (always takes a parameter), C (takes a parameter when set), and D (no parameter). |
| `NETWORK` | P1 | The network display name. Lets an ad-hoc connection be matched to a configured network. |
| `MODES` | P1 | The maximum number of parameterised mode changes per MODE line. Used for mass operations. |
| `NICKLEN`, `CHANNELLEN`, `TOPICLEN`, `KICKLEN`, `AWAYLEN` | P1 | Input validation and length hints. |
| `STATUSMSG` | P1 | Recognise messages to `@#chan` / `+#chan` and display them as such. Allow sending them too. |
| `EXCEPTS`, `INVEX` | P1 | Enable the ban-exception (`+e`) and invite-exception (`+I`) lists. |
| `EXTBAN` | P2 | Understand extended bans, e.g. a quiet as `~q:` or `m:`, for display and for `/quiet`. |
| `TARGMAX`, `MAXTARGETS` | P2 | Combine targets in one command when allowed. |
| `MONITOR`, `WATCH` | P1 | Choose the notify-list mechanism (see [presence](../features/presence.md)). |
| `ELIST` | P2 | Server-side filtering for `/list`. |
| `WHOX` | P1 | Extended WHO. |
| `CHANLIMIT` | P2 | Warn before exceeding the number of channels the server allows. |
| `UTF8ONLY` | P1 | The server relays only UTF-8. See [connection](connection.md#character-encoding). |
| `BOT` | P2 | Bot mode letter. |
| `SAFELIST` | P2 | Whether `/list` is safe on big networks. |
| `LINELEN` | P2 | The line-length override. |

## Casemapping

**P0.**

- Support `ascii`, `rfc1459` and `strict-rfc1459`. Use `rfc7613`/`precis` if advertised (P2).
- All nick and channel comparisons go through the connection's casemapping: buffer lookup, user lists,
  ignore matching, highlight matching, notify list, query routing.
- Before `005` arrives, assume `rfc1459`.

## Channel and user modes

- Parse MODE changes using `CHANMODES` and `PREFIX` to know which modes consume parameters. **P0**
- Update channel state: status prefixes, key, limit, flags, and list modes when the lists are open. **P0**
- Display (**P1**):
  - **Human-readable** (default): one event per meaningful change, e.g. "alice gives channel operator
    status to bob", "alice sets ban on *!*@spam.host".
  - **Raw**: show the mode string as received. This is a setting.
- Show the current channel modes and own user modes (`221 RPL_UMODEIS`). **P1** Own user modes: **done**,
  in the [status strip](../features/input.md#the-status-strip), and as "Your user modes: +ix" after each
  change of ours and for `221`.
- Mass mode operations are batched according to `MODES`, e.g. `MODE #c +ooo a b c`. **P1**

### Ban mask construction

When banning by nick, the client builds a mask from the user's known hostmask. The default type is
configurable. **P1**

| Type | Example |
|---|---|
| Host only | `*!*@host.example.com` |
| Domain | `*!*@*.example.com` |
| User and host | `*!user@host.example.com` |
| User and domain | `*!user@*.example.com` |
| Nick only | `nick!*@*` |
| Account (extban, if supported) | `$a:account` |

If the hostmask is unknown, do a `USERHOST`/`WHO` first, or fall back to `nick!*@*` with a notice.

**Done** (`banmask.rs`), except the account type (no extbans yet) and the lookup (the fallback with a note is
used):

- The user part drops the `~` of a missing ident: `~bob` becomes `*bob`.
- "Domain" of an IPv4 address is its /24 (`198.51.100.*`), of an IPv6 address its /64 (`2001:db8:1:2::/64`),
  of a name everything after the first label (`*.isp.example`); a two-label name or a vhost like `user/bob`
  stays whole.
- Cloaks need nothing special: an address cloak (`btz2sqlp.n34eks32.5ecbfek3.ip`) gives its /24
  (`*.n34eks32.5ecbfek3.ip`), a colon-separated IPv6 cloak drops its first segment (`*:mkrsuaym:2qwxzqks:ip`).
- The default type is `input.ban_type`; the nick menu's Ban submenu lists every type's mask.

## Numerics we handle explicitly

Anything not listed is shown in the server buffer (or the current buffer, by setting) as generic server text.

| Group | Numerics | Handling |
|---|---|---|
| Welcome | 001–004 | Registration complete, server name, own nick. |
| ISUPPORT | 005 | See above. |
| MOTD | 375, 372, 376, 422 | Show it in the server buffer. Option to skip the MOTD display (it still counts as the registration end marker). |
| Topic | 331, 332, 333 | Topic text, setter and timestamp. |
| Names | 353, 366 | Populate the user list. Multi-prefix and userhost-in-names aware. |
| WHO / WHOX | 352, 354, 315 | User details. Used silently for away tracking and host discovery. Shown when the user asked for it. |
| WHOIS | 311, 312, 313, 317, 318, 319, 301, 307, 320, 330, 335, 338, 378, 379, 671, 276 | Rendered as a grouped WHOIS block: name, server, oper, idle and sign-on, channels, away, identified, account, bot, real host or IP, secure connection, certificate fingerprint. |
| WHOWAS | 314, 369 | Like WHOIS. |
| Away | 301, 305, 306 | Their away reply (show once per user, by setting). Own away state changed. |
| Lists | 367/368 (ban), 348/349 (exempt), 346/347 (invite), 728/729 (quiet) | Feed the list editor (see [channels](../features/channels.md)). |
| LIST | 321, 322, 323 | Feed the channel browser. |
| Channel info | 324 (modes), 329 (creation time) | Channel state. |
| Invite | 341, INVITE | "You invited X" / "X invites you to #c". |
| MONITOR | 730–734 | Notify list (online, offline, list, list end, list full). |
| WATCH | 600–607 | Notify list fallback. |
| ISON | 303 | Notify list fallback. |
| Nick errors | 431, 432, 433, 436, 437 | See [registration](registration-and-auth.md#nick-collisions). |
| Join errors | 403, 405, 471, 473, 474, 475, 476, 477, 489, 520 | A clear, specific message: full, invite-only, banned, bad key, registered-only, TLS-only. Offer to retry with a key when it applies. |
| SASL | 900–908 | See [registration](registration-and-auth.md#sasl-details). |
| Errors | 4xx/5xx generic | Shown in the relevant buffer with the command context. |

## Server messages

| Message | Priority | Handling |
|---|---|---|
| `PRIVMSG`, `NOTICE` | P0 | Routed to buffers (see [buffers](../features/buffers.md#routing-rules)). CTCP is detected (see [ctcp](ctcp.md)). |
| `JOIN`, `PART`, `QUIT`, `KICK`, `NICK`, `TOPIC`, `MODE`, `INVITE` | P0 | State updates and events. |
| `KILL`, `ERROR` | P0 | Disconnect reason. |
| `WALLOPS` | P2 | Shown in the server buffer when wallops display is enabled. |
| `ACCOUNT`, `AWAY`, `CHGHOST`, `SETNAME` | P1 | Driven by IRCv3 caps. |
| `BATCH`, `TAGMSG`, `FAIL`/`WARN`/`NOTE` | P1 / P2 | See [ircv3](ircv3.md). |
| Server notices (`NOTICE` from the server, or before registration) | P0 | Server buffer, or a dedicated server-notices buffer (setting). |
