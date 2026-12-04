# sanircd — Design Basics

- **Status:** Draft
- **Date:** 2026-11-30

sanircd is an IRC server written in Rust, the companion to the [sanirc](../client/README.md) client, which
lives in the same repository and workspace. This document
sets the scope, the architecture and the first milestones. It does not restate the IRC protocol; the specs
below are the source of truth for wire behaviour.

## Specifications

Where two documents disagree, the one higher in the list wins.

| Document | Role |
|---|---|
| [Modern IRC Client Protocol](https://modern.ircdocs.horse/) | **Primary reference.** A living document that describes IRC as it is actually implemented today, including ISUPPORT and numerics. |
| [IRCv3 specifications](https://ircv3.net/specs/) | Capability negotiation, message tags, and every extension listed under [Capabilities](#capabilities). |
| [RFC 7194](https://www.rfc-editor.org/rfc/rfc7194) | Default port for IRC over TLS (6697). |
| [RFC 2812](https://www.rfc-editor.org/rfc/rfc2812) | Client protocol (2000). The most recent RFC, but superseded in practice by Modern IRC. |
| [RFC 2811](https://www.rfc-editor.org/rfc/rfc2811) | Channel management (2000). Background for channel modes and privileges. |
| [RFC 1459](https://www.rfc-editor.org/rfc/rfc1459) | The original protocol (1993). Historical context only. |
| [RFC 3629](https://www.rfc-editor.org/rfc/rfc3629) | UTF-8, the definition of "valid" for [UTF8ONLY](#input-handling). |

Server-to-server protocols (RFC 2813, TS6, …) are out of scope, see [Non-goals](#non-goals).

## Goals

1. **Modern by default.** TLS on 6697 is the normal case, plaintext is an opt-in listener. IRCv3 capability
   negotiation is a first-class part of the design, not a bolt-on.
2. **UTF-8 only, forgiving otherwise.** The server advertises `UTF8ONLY`, and a line that isn't valid UTF-8
   ends the connection with an `ERROR` that says where. Everything else that is merely sloppy (odd line
   endings, stray NULs, bad tag escapes) is handled the way the shared message layer already handles it for
   the client (see [Input handling](#input-handling)).
3. **Extensible through capabilities.** Adding a standard IRCv3 capability or a custom sanirc capability
   follows the same path and touches as little existing code as possible.
4. **Built-in services, later.** Accounts, nick and channel registration will live inside the server process,
   not in a separate services daemon. The early architecture must leave room for that without implementing it.
5. **Testable without sockets.** Like sanirc ([ADR 0001](../client/decisions/0001-sans-io-protocol-core.md)),
   the protocol core is sans-IO, so whole client sessions can be scripted as tests.

## Non-goals

- **Server linking.** sanircd is a single server. No server-to-server protocol, no netsplits. This keeps
  channel and nick state authoritative in one place, which also makes built-in services simple. Revisit only
  if there is a concrete need.
- **Legacy encodings.** No Latin-1 fallback, no per-client charsets. UTF-8 or disconnect.
- **Compatibility with other ircds' config formats or modules.**
- **Services in the first milestones.** No accounts, no SASL, no registered channels until the base server is
  solid. The data model reserves space for them (see [Room for built-in services](#room-for-built-in-services)).

## Feature baseline

### Users

- Connection registration with CAP negotiation, NICK and USER. A server password (PASS) is optional per listener.
- Nick changes, AWAY, QUIT, WHOIS, WHO, WHOWAS, private messages and notices.
- **MONITOR** (IRCv3): a per-user list of nicks (`limits.monitor`, default 100, advertised as `MONITOR=`).
  `730`/`731` are sent when one comes online (registration, a nick change to it) or goes offline (quit, a
  nick change away; a change of case only is neither). `MONITOR +`, `-`, `C`, `L`, `S`; `734` past the
  limit.
- **WHOWAS:** the last `limits.whowas` nicks (default 1000), kept when a user quits or changes nick.
- **Questions about the server:** VERSION (`351` and the `005` lines again), TIME, ADMIN (from `[admin]`;
  `423` without), INFO, HELP/HELPOP (syntax per command; the index lists what the user may use, operator
  commands only for operators).
- **Missing parameters:** `461` carries the command's syntax (`Not enough parameters; usage: …`) when the line
  has room. The syntax comes from the HELP table, or from `CommandSpec::usage` for modules' commands.
  Operator commands answer non-operators with `481` before their parameters are looked at, so the syntax only
  reaches those who may use it.
- **Version policy:** clients only ever see major.minor (`sanircd-0.1`, in `002`, `004`, WHOIS, VERSION and
  INFO), so a patch release fixing a known weakness isn't advertised. The full version is only in the
  server's own log.
- **Host names** (done; `[connections] resolve_hosts`, default on):
  - When a client connects, the core asks the driver to look up the address (`Output::Resolve`), and
    registration waits for the answer (`Server::resolved`), at most `resolve_timeout` seconds (default 5).
    The client sees `*** Looking up your hostname...` and then `*** Found your hostname` or
    `*** Couldn't look up your hostname`.
  - The driver does the reverse lookup (`hickory-resolver`, with the system's DNS settings) and uses the name
    only if a forward lookup of it leads back to the address, so a reverse zone alone can't fake a host.
  - The core then checks the name: lowercased, letters, digits and inner hyphens, at most 63 characters, not
    an address or an `.arpa` name. Anything else, no answer, or an answer after the timeout means the address
    is used.
  - A user keeps its real host (`User::real_host`, the name or the address) and its address apart from the
    host others see. K-lines and `[[oper]]` hosts match both the real host and the address, so IP and CIDR
    K-lines keep working on users that have names.
- Registration timeout, ping timeout, and a per-client send-queue limit: a client that cannot keep up is
  disconnected instead of making the server buffer without bound.
- Per-IP connection limits and incoming flood limits.

### Host cloaking

Done. Others see a cloak instead of a user's address or host name, while bans keep working.

- **Connect modes** (`[connections] user_modes`, default `+ix`): every connection has them the moment it
  exists, before NICK, USER or CAP, and its cloak is computed in the same step. So the real host is never
  what anyone sees first, whatever happens later (a host name lookup, a SASL login, a ghost replacement).
  After the MOTD the client is told: `MODE alice +ix`, and `396 alice <cloak> :is now your displayed host`.
  These only report what applied from the first line.
- **Cloaks** (`cloak.rs`) are keyed hashes: HMAC-SHA256 with the `[cloak] key`, 40 bits per segment as 8
  base32 characters. The same input always gives the same cloak; without the key nobody can compute one (a
  plain hash of all 2³² IPv4 addresses could simply be looked up). The server refuses to start with `x` in
  `user_modes` and no key; `sanircd --gen-cloak-key` makes one.
  - **IPv4:** `S(/32).S(/24).S(/16).ip`, e.g. `k3x9q2ab.mf7ttq2z.a2b3c4d5.ip`, so `*.mf7ttq2z.a2b3c4d5.ip` bans
    the /24 and `*.a2b3c4d5.ip` the /16.
  - **IPv6:** `S(/64):S(/48):S(/32):ip` (privacy addresses change within a /64).
  - **Host names** keep their domain: `foo.bar.example.net` → `S(name).example.net`, with three labels kept
    under a two-label suffix from our own list (`example.co.uk`), and at least one label always hashed
    (`mybouncer.net` → `S(name).net`). The list is ours so cloaks don't change with a dependency update.
  - Logging in doesn't change the host: no account-based cloaks (`user/<account>` elsewhere). Hosts that
    aren't derived from the connection would be vhosts, later.
- **The shown host** is decided in one place (`Core::refresh_host`): with `+x` the host name's cloak, else
  the address's; without `+x` the real host. Everything that can change it goes through that function (the
  connection, the lookup's answer, `MODE ±x`, `SET CLOAK`). Before registration it just applies; after, it
  goes out as `CHGHOST` (or a quit and rejoin without the capability) and the user gets `396`.
- **Opting out:** `MODE <nick> -x` shows the real host (e.g. a bouncer on one's own domain); `+x` brings the
  cloak back. For an account, `NickServ SET CLOAK OFF|ON` (saved; INFO shows it to the account's users) turns
  it off for everyone logged in to it, and on every later login. With SASL that is before registration, so
  such a user is never shown cloaked; a late IDENTIFY changes the host once.
- **Bans see through cloaks:** `+b`, `+e` and `+I` match the user by every host it can be known by: the shown
  host, the real host and address, and both cloaks (address, host name). A ban on an address works on a
  cloaked user, a ban on a cloak on one showing the real host. K-lines and operator hosts match the real
  host and address. Channel masks with a `/` are only ranges when an address comes before it.
- **Who sees the real host:** the user and operators, in WHOIS (`378 … :is connecting from *@<host> <ip>`,
  when it adds something), and operators in server notices. `004` lists `x` only with cloaking configured;
  without it `+x` is an unknown flag.
- **Tests:** the script harness fails any line that shows a cloaked user's real host or address to anyone but
  them or an operator, in every fixture with cloaking on.
- **Later, attaching a returning connection to its ghost** (instead of replacing it) must follow the same
  rule: the existing user keeps its modes, the new connection brings none, only what depends on the
  connection is recomputed, and a `CHGHOST` goes out only when the result really differs (usually it does:
  a new address after a router restart).

### Channels

Channels are created by joining them and disappear when the last member leaves. A registered channel's
state lives on in ChanServ and comes back when it is created again (see
[Room for built-in services](#room-for-built-in-services)).

**Privileges.** The first user to join (and thereby create) an unregistered channel becomes its operator; in a
registered channel, ranks come from ChanServ's access list. Channel privileges are ranked; each rank can do
everything the ranks below it can (`PREFIX=(qaohv)~&@%+`):

| Rank | Prefix | Mode | Can |
|---|---|---|---|
| Owner | `~` | `q` | Everything; grants and takes owner and admin. ChanServ gives it to a channel's founder. |
| Admin | `&` | `a` | Everything an operator can; protected from operators. |
| Operator | `@` | `o` | All channel modes, grant or remove operator, moderator and voice, kick up to operator (other operators included). |
| Moderator (half-op) | `%` | `h` | Kick and ban users without a rank or with voice, give and take voice, set the topic when it is locked, invite. |
| Voice | `+` | `v` | Speak when the channel is moderated. |

Lower ranks can't kick or demote higher ones: operators kick and deop operators, but not admins or owners;
moderators only touch members ranked below them. Anyone may give up their own rank.

The rank table is data, not code: a rank is a row, which also changes the advertised `PREFIX`, not the
permission checks. Checks compare ranks ("at least moderator"), never specific modes.

**Channel modes:** no external messages (`n`), topic lock (`t`), moderated (`m`), invite-only (`i`), key
(`k`), user limit (`l`), secret (`s`), and the lists: bans (`b`), ban exceptions (`e`, matching users get
past bans for joining and speaking) and invite exceptions (`I`, matching users join a `+i` channel without
an invite). New channels get `+nt`. Mode letters and their kinds are defined in one table that also produces
`CHANMODES` for ISUPPORT (`CHANMODES=beI,k,l,imnst`, `EXCEPTS`, `INVEX`).
- The three lists share one limit (`MAXLIST=beI:<max_list>`). `+e` and `+I` are only shown to `%` and up (and
  operators), since they say who gets in.
- ChanServ keeps all three for registered channels.
- **KNOCK `<#channel> [:message]`** asks a `+i` channel for an invite. Members who could invite (`%` and up)
  get `710`, the knocker `711`; once a minute per channel (`712`).
- **List masks are lenient:** hosts will be cloaked for regular users, so wildcards work anywhere in the host
  and are kept as written (`*!*@*.51.100.*`). CIDR is accepted too and normalized (`198.51.100.0/24`).

### Server operators

Done. Operators come from `[[oper]]` entries in `sanircd.toml`:

- **Entries.** Each has a `name` (only for `OPER`, not a nick or an account), an argon2 `password` hash (made
  with `sanircd --hash-password`), and required `hosts`: `user@host` masks the operator may connect from.
  `[]` disables the entry; `["*@*"]` allows any host.
- **OPER.**
  - No matching name and host: `491`, without saying which part was wrong.
  - Otherwise the password is checked as a job, off the core thread.
  - Success: `381` and user modes `+o` and `+s`.
- **Privileges.** All operators are equal:
  - `KILL` (not services' pseudo-users);
  - `WALLOPS` to users with `+w`;
  - `REHASH`, also on SIGHUP on Unix;
  - `DIE`, the same shutdown as Ctrl-C;
  - **channel override:** MODE, KICK, TOPIC and INVITE in any channel, even without being in it. Joining
    through `+i`/`+k`/`+l`/bans isn't part of it.
- **User modes.** `+o` only comes from OPER, and `-o` takes `+s` along. `+s` is for operators only; `+w` is for
  anyone.
- **Server notices** go to users with `+s`: OPER (success and failure), KILL, REHASH, DIE, and every override
  that was actually needed. Connections aren't announced (too noisy).
- **REHASH** re-reads the same file with the same command-line flags.
  - Applied at once: MOTD, limits, operators.
  - Changes to `[server]`, `[listen]`, `[tls]`, `[services]` and `[log]` are listed as needing a restart.
  - A broken file changes nothing, and the error is in the notice.
- **Queries.** WHOIS shows `313`, WHO the `*` flag, and LUSERS counts operators (`252`).

### Protection

Done (M4):

- **Per-IP limits** (`[connections]`): at most `per_ip` connections open at once (default 5) and
  `per_ip_per_minute` new ones (default 10) per address. IPv6 addresses count per network
  (`ipv6_prefix`, default 64).
  - A connection over a limit gets `ERROR` with the reason and is closed before registering. It isn't
    counted, and it's logged but not announced to operators (an attack would flood them).
  - REHASH applies changes.
- **`exempt`:** addresses and ranges (default `127.0.0.1` and `::1`) that skip the per-IP limits and K-lines.
  Operator status can't be used for this, because these checks happen before OPER.
- **Operators' flood limit:** after OPER it's raised to a burst of 50 at 10 lines per second (from 10 at 2/s),
  but not removed.
- **K-lines** (operators):
  - `KLINE [duration] <user@host> [:reason]` bans a `user@host` mask; a bare host means `*@host`. Durations
    are `30m`, `2h`, `1d`, `1w`, groups like `1h30m`, or plain seconds; without one the K-line is permanent.
    `*@*` and `/0` ranges are refused as too broad. The same mask again updates it.
  - Matching users online are disconnected (`K-lined: <reason>`), except operators and exempt connections,
    and a server notice lists who was and wasn't disconnected.
  - New connections are refused at registration with `465`.
  - `UNKLINE <mask>` removes one, in any notation of the same mask. `STATS k` lists them (`216`/`219`).
  - Saved in `sanircd-store` (through a ban store the binary gives the core; writes run as jobs). Expired
    K-lines are dropped as they are found.
- **Masks** that operators write about real addresses (K-lines, `exempt`, `[[oper]]` hosts) take CIDR and
  are strict (channel lists are lenient, see [Channels](#channels)):
  - host bits are zeroed (`198.51.100.123/24` is `198.51.100.0/24`);
  - IPv4 wildcards over whole trailing parts are converted (`198.51.100.*` is `/24`, `198.51.*` is `/16`);
  - other address wildcards (`198.*.100.*`, `198.51.100.1*`, anything in IPv6) are errors;
  - host names keep plain wildcards.

  Masks are shown and saved normalized, so different notations of the same range are the same mask.

## Architecture

### Overview

```
                  ┌──────────────────────── sanircd process ──────────────────────────┐
                  │                                                                    │
 client ──TCP/TLS──► connection task  ─┐                                              │
                  │  TLS, framing,     │   validated messages      ┌──────────────┐   │
 client ──TCP/TLS──► UTF-8 check,      ├──────────────────────────►│  core        │   │
                  │  parse, recv flood │                           │  (sans-IO,   │   │
 client ──TCP/TLS──► limit, send queue ◄───────────────────────────┤  one owner   │   │
                  │                    │   encoded lines, closes,  │  of all      │   │
                  │        ...        ─┘   deadlines, jobs         │  state,      │   │
                  │                                                │  modules)    │   │
                  │                                                └──────▲─────▲─┘   │
                  │  listeners · timers · signals · config reload ────────┘     │     │
                  │  blocking pool: runs jobs, returns results ─────────────────┘     │
                  └────────────────────────────────────────────────────────────────────┘
```

Three kinds of components:

- **Connection tasks**, one per connection, running in parallel. Each owns its socket and does everything that
  needs no shared state: TLS, splitting the byte stream into lines, the [UTF-8 check](#input-handling),
  parsing, the incoming flood limit, and draining the outgoing queue. Only parsed, valid UTF-8 messages reach
  the core.
- **The core**, a single state machine that owns all shared state: users, sessions, nicks, channels,
  memberships, capabilities. [Modules](#modules) run inside it. It runs on one task and processes one input at
  a time, so there are no locks and no ordering races (a JOIN and a KICK can never interleave halfway). This
  is the model classic ircds use, and a single thread handles many thousands of clients because the expensive
  parts (TLS, parsing, encoding) happen elsewhere.
- **The blocking pool** runs [jobs](#jobs): slow work a module hands out (password hashing, durable writes).

### Concurrency

The decision: one core task that holds all state, plus one task per connection for IO.

- **Core task.** Inputs are handled one at a time, in order. That gives one global order of events (everyone
  sees a JOIN before the PRIVMSG that follows it) and makes tests deterministic.
- **Connection tasks.** The TLS handshake, framing, the UTF-8 check, parsing, fakelag and writing run in parallel,
  outside the core.
- **Slow work goes out as jobs.** Nothing that blocks or takes long runs on the core task.

Delivery (rendering and fan-out, see [below](#events-and-per-recipient-rendering)) happens in one place, so it
can move off the core thread later if measurements call for it. A load benchmark drives the core without
sockets: `cargo run --release -p sanircd-core --example load`.

### The core is sans-IO

The core never touches sockets, clocks or the runtime.

- **Inputs:** a connection opened (session id from the driver, IP address), a validated message, a line that
  was too long (`417`) or had no parseable command (`421`), a connection closed, a job finished, the current
  time (timeouts), shutdown. Config reload comes later.
- **Outputs:** an encoded line for a session, "close this session once its lines are written", a log line, a
  job to run. The core also reports the next instant it wants to be woken (ping and registration timeouts).

A thin driver feeds the core from a channel and carries out its outputs. Tests drive the core directly:
"client A sends `JOIN #x`, expect these lines for A and these for B", with a fake clock. The same scripts can be
replayed against the real server over sockets.

The core must never block on a slow client. Outgoing lines are handed to the connection task's bounded queue;
if the queue is full (the client's send-queue limit is exceeded), the driver closes that connection and tells
the core.

### Users and sessions

The core keeps the person and the connection apart:

| | Id | Holds |
|---|---|---|
| **Session** | `SessionId`, numbered by the driver | What belongs to the socket: enabled capabilities (a bitset), CAP version and whether negotiation is in progress, ping timers, IP address. |
| **User** | `UserId`, numbered by the core | What others see: nick, user name, real name, host, account, registered, away, `+i`, channels, its sessions, and the owning module for a pseudo-user. |

Channels map `UserId` to ranks. Messages go to all sessions of the target users.

Today one user has exactly one session, and closing it removes the user. The split is groundwork for
multi-client (several connections as one user), ghost takeover and recovering users after a restart.

### Events and per-recipient rendering

This is the central idea that makes capabilities cheap to add.

Command handlers do not write lines. They build an **event** (source, command, parameters, server time, and a
message id for events users cause, such as messages, joins and nick changes) and hand it to `Core::deliver`
with the sessions that should get it. Replies and numerics are events too, without a message id.

`deliver` **renders** the event for each session's enabled capabilities. Today that means tags: `time` with
`server-time`, `msgid` with `message-tags`. Sessions with the same render-relevant capabilities (`RENDER_CAPS`)
share the encoded bytes, so an event is encoded once per distinct variant, not once per member. A session
without capabilities gets exactly the bytes it got before capabilities existed.

Other capabilities act before delivery, by choosing recipients or content: `echo-message` decides whether the
sending session gets its own message back, `multi-prefix` lists every prefix in NAMES and WHO. Later ones fit
the same two places:

- tags governed by a capability are added in rendering (`account` with `account-tag`, client `+tags` with
  `message-tags`);
- some change the shape of a line (`extended-join` adds parameters to JOIN);
- some decide whether a session gets a line at all (`away-notify`, `invite-notify`, `chghost` versus the
  fallback QUIT/JOIN pair).

`deliver` is the one place where rendering and fan-out happen, so it can later move off the core thread
without touching the handlers.

### Capabilities

A capability is declared once, in a registry (`caps.rs`), with:

| Field | Purpose |
|---|---|
| Name | e.g. `server-time`, `sasl`, or a custom vendor name. |
| Value | Optional value advertised in `CAP LS 302` (e.g. `PLAIN,EXTERNAL`). |
| Requires | Capabilities that must be enabled with it. |

The built-in ones are `account-notify`, `account-tag`, `cap-notify`, `echo-message`, `extended-join`,
`message-tags`, `multi-prefix` and `server-time`. Modules register more at startup (`CapSpec`), e.g. the
services' `sasl` and `draft/account-registration`. At most 64 can be registered; each session holds its enabled set as a
bitset, so "does this session have X" is a single bit test.

Negotiation is implemented once, generically, on top of the registry. A new capability never touches it.

- `CAP LS`: with 302, values and multi-line replies (`*` continuation); `LS 302` also enables `cap-notify`.
- `CAP LIST`: the enabled set.
- `CAP REQ`: all or nothing, `ACK` or `NAK`. Dependencies are checked, and a 302 client can't disable
  `cap-notify`.
- `CAP END`: modules are told (`on_cap_end`), then registration continues. `LS` and `REQ` hold registration
  until `END`.

Not there yet: offering a capability only under some config, and `CAP NEW` / `CAP DEL` when that changes.

Commands use a table too. The core's are in `commands::CORE_COMMANDS`; modules add theirs with a
`CommandSpec`: name, minimum parameter count, whether it is allowed before registration, and the capability it
requires (a session without it gets `421`, as if the command didn't exist). Unknown commands (`421`), missing
registration (`451`) and missing parameters (`461`) are answered in one place. Two definitions of the same
command, capability or pseudo-user nick are a startup error (`Server::with_modules` returns `Err`).

**Adding a capability**: a module declares a `CapSpec` and checks `session_has_cap` where it matters. A
built-in one is added to the registry, and to `RENDER_CAPS` with a rendering rule if it changes how lines
look. Custom capabilities for sanirc are not special-cased.

### Custom capabilities

Custom capabilities and tags follow the IRCv3 vendor namespace rules: they are prefixed with a domain we
control, e.g. `<domain>/name` for capabilities and `+<domain>/name` for client tags. The domain is still to be
decided (see [Open questions](#open-questions)).

- A custom capability is specified in [`docs/caps/`](../caps/README.md) (one file per capability) before it is
  implemented, so the client and the server implement the same written spec.
- While a capability is unstable its name carries a version, e.g. `<domain>/foo-1`. A breaking change gets a
  new name; the server may offer both during a transition. Cap values (302) carry parameters, not versions.
- Clients must not rely on a custom capability. Like every capability, sanirc degrades gracefully when it is
  absent, so sanirc keeps working on other servers and other clients keep working on sanircd.
- If a custom capability turns out to be generally useful, it can be proposed to IRCv3 later.

### Input handling

sanircd is strict about one thing, UTF-8, and otherwise forgiving in the same way as the client: the
connection task reuses the shared framer and parser from `sanirc-proto`, whose leniency is deliberate. Those
workarounds exist for real peers that misbehave, and a server meets the same peers as a client.

**Invalid UTF-8 ends the connection.** sanircd advertises the `UTF8ONLY` ISUPPORT token: it only accepts and
only relays valid UTF-8. Each line is checked after framing and before parsing. A line that isn't valid UTF-8
(anywhere: tags, source, command or parameters) gets `ERROR :Invalid UTF-8 at byte <n>`, which is flushed
before the connection closes. Nothing after the bad line is processed. This is deliberately stricter than the
softer `FAIL … INVALID_UTF8` rejection the UTF8ONLY spec allows: a client that sends broken text is buggy, and
quietly dropping its input hides the bug.

**A line past the hard cap ends the connection too.** A line may be at most 8703 bytes (8191 of tags plus a
512-byte message). A client that goes past that without a line end gets `ERROR :Line too long (over 8703
bytes)` the moment it does, and the connection closes. No honest client sends that, and staying connected
would only mean reading and discarding whatever it keeps sending.

Before closing for good after an `ERROR`, the server keeps reading and discarding for up to 2 seconds. A
socket closed with unread data makes the OS send a reset, and a client still sending (some systems, Windows
among them, then discard what was not read yet) could lose the `ERROR` that says why.

**Everything else is tolerated**, as the shared layer already does:

| Input | Handling |
|---|---|
| Line endings | CRLF, a bare LF and a bare CR all end a line. Empty lines are ignored. |
| NUL bytes | Stripped. |
| Tag escapes | Unescaped as the message-tags spec says: an unknown escape drops the backslash, a lone trailing backslash is dropped. |
| A source prefix from a client | Ignored, as Modern IRC says. The server always uses the client's real source. |
| Oversized lines | Within the hard cap, a message body over 512 bytes or client tags over the message-tags limit are answered with `417 ERR_INPUTTOOLONG` and not processed. The client stays connected. (Past the hard cap, see above.) |
| No command | A line with only tags or a source is dropped. |

Protocol errors are not input errors either: an unknown command, too few parameters, a nonexistent target or
missing privileges are answered with the usual numeric or standard reply, and the client stays connected.

Because UTF-8 is checked at the boundary, everything inside the core is valid UTF-8 and can use plain Rust
strings. There is no byte-versus-text handling in the core at all.

### Identifiers and casemapping

`CASEMAPPING=ascii` to start: nicks and channel names compare case-insensitively on ASCII letters only. Nicks
are restricted to ASCII at first. Channel names may contain any UTF-8 apart from the characters the protocol
reserves. Unicode-aware nick folding (PRECIS) is a possible later step and would be a deliberate, separate change.

### Modules

Code outside the core (built-in services first) plugs in as a module: `trait Module: Send` in `module.rs`,
passed to `Server::with_modules` at startup. A module declares, once:

| Declaration | What it adds |
|---|---|
| `name` | For error messages and logs. |
| `caps` | Capabilities (`CapSpec`), negotiated like the built-in ones. |
| `commands` | Commands (`CommandSpec`), dispatched to `on_command`. |
| `isupport` | ISUPPORT tokens. |
| `pseudo_users` | Users it speaks as (NickServ, ChanServ). |

Hooks all have defaults that do nothing:

| Hook | When | Called |
|---|---|---|
| `on_command` | One of its commands, with at least the minimum parameters | Directly |
| `can_join` | Before a user joins a channel (which may not exist yet). The first `Refusal { numeric, text }` of any module wins. | Directly |
| `on_cap_end` | `CAP END` arrived; registration continues once it returns | Directly |
| `on_join` | After a join, with whether it created the channel | Queued |
| `on_nick` | After a nick change | Queued |
| `on_registered` | After a user completed registration (after the welcome burst) | Queued |
| `on_session_closed` | After a session ended (the user may be gone with it) | Queued |
| `on_pseudo_message` | A PRIVMSG or NOTICE to one of its pseudo-users | Queued |
| `on_job_done` | A job it spawned finished | On the job's input |
| `on_timer` | A timer it set with `Ctx::schedule` is due | From `Server::timeout` |
| `channel_template` | A JOIN is about to create a channel; a module that keeps it returns its saved state (the first answer wins), and the channel starts registered | Directly |
| `on_channel_changed` | A registered channel's topic, flags, key, limit or bans changed | Queued |

Hooks that report something that happened are queued while an input is handled and run after it
(`Server::run_hooks`), including those the hooks themselves cause, until none are left. So a module is never
re-entered while it runs. Only `on_command`, `can_join` and `on_cap_end` are called synchronously, because
their answer matters before the core goes on.

**`Ctx`.** A module acts only through `Ctx`, a facade that keeps the core's invariants (nick table,
memberships, delivery):

| Area | What it offers |
|---|---|
| Lookups | A user's details, a nick's user, a session's user, its IP address, whether it has a capability; whether a nick is valid; the time and server name |
| Sending | A numeric or any line to one session; a NOTICE or PRIVMSG as one of its pseudo-users to all sessions of a user |
| Changes | Log a user in or out (`set_account`, which also sends `ACCOUNT` to `account-notify` sessions sharing a channel), grant or take a rank (announced as MODE), force a nick change, disconnect a session |
| Channels | A channel's members, ranks and state; the channels a user is in; mark a channel registered or not |
| Other | Spawn a [job](#jobs), set a timer (`schedule`), write a log line |

**Pseudo-users.** A module's pseudo-users are created at startup as registered users without sessions, with
the host `services.<server name>`. Their nicks are reserved, they show up in WHOIS and WHO, and messages to
them go to the owning module (`on_pseudo_message`). No pseudo-server, no link protocol.

### Jobs

Slow work (hashing a password, a durable write) never runs on the core task. A module calls
`Ctx::spawn` with a boxed closure (`FnOnce() -> Box<dyn Any + Send> + Send`); the core emits `Output::Job`
with a `JobId` and remembers which module spawned it. The driver runs the closure with `spawn_blocking` and
feeds the result back with `Server::job_done(id, result, now)`, which hands it to that module's `on_job_done`.

The core never runs a job itself. Tests run them on demand.

### Persistence

`sanircd-store`: SQLite (WAL, `synchronous=FULL`) behind a writer thread. The rules:

- **All state is loaded before the server listens.** `Store::open` returns the store and a snapshot; the
  binary hands the snapshot to the services before binding. Reads (a SASL login, an access list on join)
  come from memory, never from the store.
- **A write that confirms something to a user is confirmed only once it is durable**: an account registered,
  a password changed, a certificate fingerprint added or removed, an account dropped (later: channels,
  access changes). These calls block until
  committed, so they run inside jobs.
- **Group commit:** the writer takes everything queued, runs it in one transaction (a savepoint per request,
  so one failure doesn't fail the others), commits once, then answers each request.
- **The flow:** the module reserves the name in memory as pending, spawns a job (hash the password, then
  insert), and confirms to the user when the job result arrives, or drops the reservation if it failed.
- **Writes that confirm nothing** (last-seen times) are fire-and-forget.
- **Schema versions** in `PRAGMA user_version`; a database newer than the server is refused.

### Room for built-in services

Services are one module, `Services` in the `sanircd-services` crate, with a submodule per service.

- **Accounts in the data model.** Every user has an optional account, set only by modules (`set_account`).
  WHOIS (`330`), `account-tag`, `account-notify` and `extended-join` show it.
- **NickServ** (done): `/msg NickServ` REGISTER (the nick becomes the account), IDENTIFY, LOGOUT, INFO,
  SET PASSWORD, SET CLOAK (see [Host cloaking](#host-cloaking)), CERT, DROP, GHOST (disconnects someone else
  on your account's nick: `QUIT :Ghosted!`) and HELP. The
  IRCv3 `REGISTER` command (`draft/account-registration`, value `before-connect`) shares the same flow:
  the account is the nick, no email.
- **Nick protection** (done): someone using a registered nick without being logged in to it is warned and,
  unless they log in or change nick within 30 seconds, renamed to `Guest<n>` (a module timer and
  `force_nick`).
- **Ghost replacement** (done, in the core): a client coming back while its old connection is still online
  (the server notices a lost connection only at the ping timeout) gets its nick back.
  - While CAP negotiation is open, a NICK that is taken by someone logged in to an account gets no 433: the
    nick waits for registration, when the SASL result is known.
  - At registration, if the holder is logged in to the same account, its sessions are closed
    (`QUIT :Ghosted!`) and the new client takes the nick. Otherwise the client gets 433 then and registration
    waits for another NICK.
  - Without CAP negotiation, or when the holder isn't logged in, a taken nick is refused at once as before.
  - The others see a quit and a join. Attaching the new connection to the old user instead (no quit, the
    channels kept) is later work; see [Host cloaking](#host-cloaking) for the rule it must follow.
- **Passwords** are argon2id hashes, computed and checked in jobs.
- **Certificates** (`CERT ADD [fingerprint]`, `CERT DEL [fingerprint]`, `CERT LIST`; logged in only): an
  account keeps up to `[services] max_certs` (default 5) client certificate fingerprints. Without an argument
  ADD and DEL take the fingerprint of the certificate the current connection presented, so "connect with
  the certificate, log in with the password, `CERT ADD`" is all it takes. A fingerprint may be given with
  colons or in upper case; it is normalised. A fingerprint belongs to one account at most; adding one taken
  by another account says so without naming it. Pending adds are reserved in memory, so two at once can't
  both pass, and are confirmed once stored. LIST marks the current connection's certificate; INFO counts
  them. Dropping the account removes them. REGISTER doesn't add one by itself. `max_certs = 0` turns client
  certificates off: CERT is refused (and left out of HELP and INFO), and SASL offers only `PLAIN`. Stored
  fingerprints are kept for when they are turned on again. The TLS listener then doesn't ask for client
  certificates at all, so there is no fingerprint and no WHOIS `276` either.
- **ChanServ** (done): `/msg ChanServ` REGISTER (logged in and operator or above in the channel; you become
  its founder and get `~`), INFO, ACCESS LIST/ADD/DEL, SET FOUNDER (the old founder stays as admin), DROP and
  HELP.
  - **The access list** holds one role per account: owner (the founder), admin, op, halfop or voice. Admins
    and the founder change it, only below their own role. Changes take effect at once for members logged in
    to the account.
  - **Ranks** come from the access list only, on join and when someone logs in while in the channel. Nobody
    gets operator for creating a registered channel. With SASL the login comes before the join, so the rank
    is there right away; and since ChanServ is in the server, it is right from the first client after a
    restart.
  - **Saved state:** a registered channel remembers its topic, modes (flags, key, limit) and bans. Changes are
    saved as they happen (`on_channel_changed`); when the channel is created again (after it emptied, or
    after a restart) it starts with them (`channel_template`), so the key and bans apply to its first joiner
    too.
  - Dropping an account drops the channels it founded.

Where an IRCv3 spec exists, it is preferred over a services command.

### Login and SASL

The NickServ module provides the `sasl` capability and the `AUTHENTICATE` command itself. The core only holds
registration until `CAP END` and tells modules (`on_cap_end`), so SASL needs nothing special in the core.

- **SASL is the main way to log in.** `PLAIN` and `EXTERNAL` (`sasl=PLAIN,EXTERNAL`; an unknown mechanism
  gets `908` with that list); payloads in 400-byte chunks, at most 1600 bytes of base64. Before or after
  registration; `CAP END` during SASL aborts it (`906`).
- **EXTERNAL** logs in to the account that holds the connection's client certificate fingerprint (see
  "Client certificates" under [Milestones](#milestones) and NickServ `CERT`). The client answers `AUTHENTICATE +` with `+` (no
  authorization identity) or the base64 account name, which must name that account. No certificate, an
  unknown one or a different account name: `904`, counted as a failed login like a wrong password. No job is
  needed: the lookup is in memory.
- In a session that negotiated `sasl`, NickServ refuses `IDENTIFY` and points to SASL.
- Without `sasl`, `IDENTIFY` is the fallback.
- If SASL fails, that session stays logged out. To retry, the client reconnects.
- **Failed logins** (SASL, IDENTIFY, DROP): after five on one connection it is closed ("Too many failed
  login attempts").

## Code layout

The server's crates live in `server/` of the shared workspace, next to `client/` and `shared/`, with the same
conventions (edition 2024, `unsafe_code = "forbid"`, clippy clean with `-D warnings`).

The binary reads `sanircd.toml` from the working directory (or `--config <path>`); without one it runs on the
defaults. `sanircd.example.toml` in the repository shows every setting. Flags (`--listen`, `--tls-listen`,
`--tls-cert`, `--tls-key`, `--name`, `--network`, `--motd`, `--db`, `--log-level`) override single settings.

| Crate | Folder | Role |
|---|---|---|
| `sanirc-proto` | `shared/` | The role-neutral message layer, shared with the client: parsing, encoding, tags, casemapping, ISUPPORT and mode types. Its ADR already anticipates reuse by a server. |
| `sanircd-core` | `server/` | The sans-IO server: users and sessions, channels, registries (capabilities, commands, modes, ranks), events and per-session rendering, the module API (`Module`, `Ctx`, pseudo-users, jobs). No IO, no runtime, no clock. |
| `sanircd-net` | `server/` | The driver: listeners, TLS (rustls), connection tasks with framing, validation and queues, timers, signals, running jobs on the blocking pool, host name lookups (hickory-resolver). |
| `sanircd-services` | `server/` | Built-in services as one module: NickServ (accounts, SASL PLAIN and EXTERNAL, certificate fingerprints, the REGISTER command, nick protection) and ChanServ (registered channels, access lists). |
| `sanircd-store` | `server/` | Persistence: SQLite on a writer thread with group commit, a snapshot loaded before listening, confirmed writes (called from jobs). |
| `sanircd-config` | `server/` | The config file (TOML): server and network name, listeners, TLS certificate, MOTD (a file or the text), limits, services settings, log level. Every setting has a default; unknown keys and bad values are errors with the line they're on; relative paths are relative to the file. Operators and which capabilities are enabled come later. |
| `sanircd` | `server/` | The binary: reads config, sets up logging, runs the driver. |

**Reusing `sanirc-proto` input handling.** The server uses the same framer and parser as the client, with
their leniency (see [Input handling](#input-handling)). The framer's `overflows()` counter tells the
connection task when a line was dropped for its length. The UTF-8 check is small enough to sit in the
connection task (`std::str::from_utf8`, whose error gives the byte position). Anything more that both sides
need belongs in `sanirc-proto`, as long as it stays role-neutral.

**Runtime.** The driver uses tokio. The client uses smol only because of GPUI's executor; the server has no
such constraint, and tokio's TLS, signal and shutdown support is the better fit. The sans-IO core keeps this
swappable.

## Testing

- **Core scripts.** Most tests drive the core directly with scripted sessions and a fake clock, asserting on the
  exact lines each client receives. Each capability gets its own scripts, with and without the capability
  enabled. The harness is `sanircd_core::testing` (feature `testing`), so module crates use it too:
  `config module=<name>` picks modules, `J: run` runs pending jobs, `T:` advances the clock.
- **Fuzzing.** The framer, the UTF-8 check and the parser see untrusted bytes and must never panic.
- **Interop.** [irctest](https://github.com/progval/irctest) is a conformance suite for IRC servers; run the
  parts that cover implemented features. The sanirc headless client (`sanirc-cli`) serves for manual testing,
  and the GUI client for custom capabilities end to end.

## Milestones

| | Milestone | Contents |
|---|---|---|
| M0 | Skeleton | Workspace, config, TLS and plaintext listeners, framing, the UTF-8 check with `ERROR` disconnects, `417` for oversized input, CAP negotiation (with an empty registry), NICK/USER registration, welcome burst with ISUPPORT and MOTD, PING/PONG, QUIT, timeouts. |
| M1 | Channels | JOIN, PART, PRIVMSG, NOTICE, TOPIC, NAMES, MODE, KICK, INVITE, LIST, WHO, WHOIS, AWAY. The rank table with operator, moderator and voice; first joiner gets operator. Channel modes listed above. |
| Services | Native services | Accounts (NickServ, SASL, the IRCv3 `REGISTER` command, nick protection), registered channels (ChanServ, access lists, saved state), owner and admin ranks, persistence. |
| M2 | IRCv3 base | `message-tags`, `server-time`, `msgid` on every message, `echo-message`, `multi-prefix`, `userhost-in-names`, `extended-join`, `away-notify`, `chghost`, `setname`, `invite-notify`, `cap-notify`, `batch`, `labeled-response`, `standard-replies`. |
| M4 | Operators | OPER, KILL, server notices, config reload (including `CAP NEW`/`DEL`), connection and flood limits tuned. |
| Later | | `chathistory`, `draft/multiline`, `draft/read-marker`, WHOX. |
| M3 | First custom capability | One small custom capability specified, implemented in sanircd and sanirc, to prove the extension path end to end. |

**Order:** the table is in working order. Before the server's own custom capabilities (M3, and the
features planned around them: threads, forms, multi-client, …), it should cover a good part of core IRC:
the services, TLS and the config file, the rest of M2, operators and the "later" basics.

**Status:** M0, M1 and M2 are done, and so are operators, the M4 protections (see
[Protection](#protection)), MONITOR, WHOWAS, the server queries, KNOCK and ban/invite exceptions. Next: M3. The incoming flood limit is a simple fakelag (a burst of 10 lines, then 2 per
second; operators 50, then 10 per second).

**TLS:** rustls (ring backend). Listeners on 127.0.0.1:6667 (plaintext) and 127.0.0.1:6697 (TLS) by
default. The certificate comes from PEM files (`--tls-cert`, `--tls-key`, default `sanircd-cert.pem` and
`sanircd-key.pem`); sanircd never makes one. Without those files and without TLS flags, TLS is skipped with a
warning; asked for explicitly, a missing or bad certificate stops the start. The handshake runs in the
connection task with a 10-second limit. The certificate's SHA-256 fingerprint is logged at startup, and WHOIS
shows TLS users (`671`). No STS yet: with a self-signed certificate it would push clients into verifying it.

**Client certificates (CertFP):** unless `[services] max_certs = 0` turns them off, the TLS listener asks for
a client certificate but doesn't require one, and accepts any (self-signed included; the handshake still proves the client holds the key). Its
fingerprint is the SHA-256 of the DER certificate in lowercase hex without colons. The connection task hands
it to the core (`Server::client_certificate`) right after the handshake, before reading the first line, so
it is known before `CAP` and `AUTHENTICATE`. Modules read it with `Ctx::session_certfp`. WHOIS shows it as
`276` to the user themselves and to operators. Accounts keep fingerprints (NickServ `CERT`), and SASL
`EXTERNAL` logs in with them (see [Login and SASL](#login-and-sasl)). Operator blocks matched by
fingerprint come later.

The core has been restructured for modules: users and sessions are separate, handlers build events that
`deliver` renders per session, capabilities and commands live in registries, and modules plug in through
`Module` and `Ctx`, with pseudo-users and jobs. M2 is done: `server-time`, `message-tags` (`msgid`,
client-only tags relayed as they are on PRIVMSG, NOTICE and `TAGMSG`; no `CLIENTTAGDENY`), `echo-message`,
`multi-prefix`, `cap-notify`, `extended-join`, `away-notify`, `userhost-in-names`, `setname` (`NAMELEN`,
default 150), `invite-notify` (to members who could have sent the invite: `%` and up in `+i` channels) and
`chghost` (with the quit-and-rejoin fallback for clients without it; used by [host cloaking](#host-cloaking),
and `Ctx::set_userhost` for vhosts later), `batch` and `labeled-response` (what a command sends back to its sender is labeled after
the command ran: `ACK`, one tagged line, or a `labeled-response` batch; a command that answers through a job
hands the label to the job), plus `account-notify` and `account-tag`. Standard replies (`FAIL`) are used by the
commands specced with them (`REGISTER`, `SETNAME`); `batch` has no other users yet (no `chathistory`,
`netsplit` or `draft/multiline`).

The services are done (see [Room for built-in services](#room-for-built-in-services)): NickServ with SASL
PLAIN and EXTERNAL (client certificates), the IRCv3 `REGISTER` command and nick protection; ChanServ with access lists and saved channel
state; owner and admin ranks; everything durable in `sanircd-store`. TLS, the config file and operators (see
[Server operators](#server-operators)) are done too.

## Open questions

1. **Vendor domain** for custom capabilities and tags. It must be a domain you control.
2. **Unicode nicks**: stay ASCII-only, or plan PRECIS casemapping from the start?
