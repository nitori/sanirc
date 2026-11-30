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
- Nick changes, AWAY, QUIT, WHOIS, WHO, private messages and notices.
- Registration timeout, ping timeout, and a per-client send-queue limit: a client that cannot keep up is
  disconnected instead of making the server buffer without bound.
- Per-IP connection limits and incoming flood limits.

### Channels

Channels are created by joining them and disappear when the last member leaves (until registered channels
arrive with services).

**Privileges.** The first user to join (and thereby create) a channel becomes its operator. Channel
privileges are ranked; each rank can do everything the ranks below it can:

| Rank | Prefix | Mode | Can |
|---|---|---|---|
| Operator | `@` | `o` | Everything: all channel modes, grant or remove any rank, kick anyone (other operators included). |
| Moderator (half-op) | `%` | `h` | Kick and ban users without a rank or with voice, give and take voice, set the topic when it is locked, invite. |
| Voice | `+` | `v` | Speak when the channel is moderated. |

The rank table is data, not code: adding `owner (~, q)` and `admin (&, a)` later, when services bring channel
founders, changes the table and the advertised `PREFIX`, not the permission checks. Checks compare ranks
("at least moderator"), never specific modes.

**Channel modes for the first release:** no external messages (`n`), topic lock (`t`), moderated (`m`),
invite-only (`i`), key (`k`), user limit (`l`), secret (`s`), ban list (`b`). New channels get `+nt`.
Ban exceptions (`e`) and invite exceptions (`I`) follow shortly after. Mode letters and their kinds are
defined in one table that also produces `CHANMODES` for ISUPPORT.

### Server operators

`OPER` with credentials from the config file, `KILL`, server notices for operators, and config reload
without a restart. Detailed operator tooling (K-lines, etc.) comes later.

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
                  │        ...        ─┘   deadlines               │  state)      │   │
                  │                                                └──────▲───────┘   │
                  │  listeners · timers · signals · config reload ────────┘           │
                  └────────────────────────────────────────────────────────────────────┘
```

Two kinds of components:

- **Connection tasks**, one per client, running in parallel. Each owns its socket and does everything that
  needs no shared state: TLS, splitting the byte stream into lines, the [UTF-8 check](#input-handling),
  parsing, the incoming flood limit, and draining the outgoing queue. Only parsed, valid UTF-8 messages reach
  the core.
- **The core**, a single state machine that owns all shared state: clients, nicks, channels, memberships,
  capabilities. It runs on one task and processes one input at a time, so there are no locks and no ordering
  races (a JOIN and a KICK can never interleave halfway). This is the model classic ircds use, and a single
  thread handles many thousands of clients because the expensive parts (TLS, parsing, encoding) happen elsewhere.

### The core is sans-IO

The core never touches sockets, clocks or the runtime.

- **Inputs:** a client connected (with its address and TLS info), a validated message from a client, a client
  disconnected, the current time, admin events (config reload, shutdown).
- **Outputs:** lines to send to a client, "close this client with this reason", and the next instant it wants
  to be woken (ping and registration timeouts).

A thin driver feeds the core from a channel and carries out its outputs. Tests drive the core directly:
"client A sends `JOIN #x`, expect these lines for A and these for B", with a fake clock. The same scripts can be
replayed against the real server over sockets.

The core must never block on a slow client. Outgoing lines are handed to the connection task's bounded queue;
if the queue is full (the client's send-queue limit is exceeded), the core closes that client.

### Events and per-recipient rendering

This is the central idea that makes capabilities cheap to add.

Command handlers do not write lines. They produce **events**: "alice sent this PRIVMSG to #rust", "bob joined
#rust", "carol was kicked". An event carries everything any client might want to know about it: source with
full hostmask, account, real name, message id, server time, label, batch, client tags.

Delivering an event to a recipient **renders** it for that recipient's enabled capabilities:

- tags are kept only if the recipient enabled the capability that governs them (the `time` tag needs
  `server-time`, `account` needs `account-tag`, client `+tags` need `message-tags`, and so on);
- some capabilities change the shape of the line (`extended-join` adds parameters to JOIN, `multi-prefix`
  lists every prefix in NAMES, `echo-message` decides whether the sender gets its own message back);
- some capabilities decide whether a recipient gets a line at all (`away-notify`, `invite-notify`, `chghost`
  versus the fallback QUIT/JOIN pair).

Recipients with the same relevant capability set get the same bytes, so an event is encoded once per distinct
variant and the encoded line is shared, not once per member. A channel of 5,000 clients typically costs a
handful of encodings.

The same event stream feeds **observers** inside the core: logging, operator notices, and later built-in
services and chat history. Features react to events instead of being called from inside every command handler.

### Capabilities

A capability is declared once, in a registry, with:

| Field | Purpose |
|---|---|
| Name | e.g. `server-time`, `draft/multiline`, or a custom vendor name. |
| Value | Optional value advertised in `CAP LS 302` (e.g. limits), computed from the config. |
| Dependencies | Capabilities that must also be enabled (e.g. `draft/multiline` needs `batch`). |
| Availability | Whether it is currently offered. It can depend on config, so a reload can add or remove it at runtime (`CAP NEW` / `CAP DEL`). |
| Tags it governs | Which tags the renderer keeps for clients that enabled it. |
| Commands it adds | Commands only accepted from clients that enabled it (e.g. `TAGMSG` with `message-tags`). |
| ISUPPORT tokens | Tokens it contributes, if any. |

Each client holds its enabled set as a small bitset, so "does this client have X" is a single bit test.
Negotiation (`LS`, `REQ`, `ACK`/`NAK`, `LIST`, `END`, version 302 values, cap-notify) is implemented once,
generically, on top of the registry. A new capability never touches negotiation code.

Commands use a registry too. Each command declares whether it is allowed before registration, its minimum
parameter count, the capability it requires (if any) and its handler. Unknown commands and missing parameters
are answered with the standard numerics from one place.

**Adding a capability**, standard or custom, is therefore: declare it in the registry, list the tags or commands
it governs, and add its rendering rule or observer. Custom capabilities for sanirc are not special-cased.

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

### Room for built-in services

Not implemented in the first milestones, but the design keeps these doors open:

- **Accounts in the data model.** Every client has an optional account from day one (always empty for now).
  `extended-join`, `account-tag` and WHOIS already render it, so enabling accounts later changes no rendering
  code.
- **Storage behind an interface.** The core gets a storage interface that is empty at first. Persistence
  (likely SQLite) runs off the core task and talks to it through the same input/output pattern as connections,
  so the core stays sans-IO.
- **Services as core features.** Built-in services are feature modules: they register commands and
  capabilities (`sasl`, `draft/account-registration`), observe events (a JOIN to a registered channel, a nick
  change) and act on state directly. No pseudo-server, no link protocol.
- **Channel ownership.** Registered channels will give their founder a rank; the "first joiner gets operator"
  rule then applies only to unregistered channels.

## Code layout

The server's crates live in `server/` of the shared workspace, next to `client/` and `shared/`, with the same
conventions (edition 2024, `unsafe_code = "forbid"`, clippy clean with `-D warnings`). `sanircd-core`,
`sanircd-net` and `sanircd` exist. `sanircd-config` doesn't yet: until it does, the binary takes
command-line flags (`--listen`, `--name`, `--network`, `--motd`).

| Crate | Folder | Role |
|---|---|---|
| `sanirc-proto` | `shared/` | The role-neutral message layer, shared with the client: parsing, encoding, tags, casemapping, ISUPPORT and mode types. Its ADR already anticipates reuse by a server. |
| `sanircd-core` | `server/` | The sans-IO server: registries (capabilities, commands, modes, ranks), clients, channels, events, rendering. No IO, no runtime, no clock. |
| `sanircd-net` | `server/` | The driver: listeners, TLS (rustls), connection tasks with framing, validation and queues, timers, signals. |
| `sanircd-config` | `server/` | The config file (TOML): listeners, TLS certificates, limits, operators, MOTD, which capabilities are enabled. Validation with useful errors. |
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
  enabled.
- **Fuzzing.** The framer, the UTF-8 check and the parser see untrusted bytes and must never panic.
- **Interop.** [irctest](https://github.com/progval/irctest) is a conformance suite for IRC servers; run the
  parts that cover implemented features. The sanirc headless client (`sanirc-cli`) serves for manual testing,
  and the GUI client for custom capabilities end to end.

## Milestones

| | Milestone | Contents |
|---|---|---|
| M0 | Skeleton | Workspace, config, TLS and plaintext listeners, framing, the UTF-8 check with `ERROR` disconnects, `417` for oversized input, CAP negotiation (with an empty registry), NICK/USER registration, welcome burst with ISUPPORT and MOTD, PING/PONG, QUIT, timeouts. |
| M1 | Channels | JOIN, PART, PRIVMSG, NOTICE, TOPIC, NAMES, MODE, KICK, INVITE, LIST, WHO, WHOIS, AWAY. The rank table with operator, moderator and voice; first joiner gets operator. Channel modes listed above. |
| M2 | IRCv3 base | `message-tags`, `server-time`, `msgid` on every message, `echo-message`, `multi-prefix`, `userhost-in-names`, `extended-join`, `away-notify`, `chghost`, `setname`, `invite-notify`, `cap-notify`, `batch`, `labeled-response`, `standard-replies`. |
| M3 | First custom capability | One small custom capability specified, implemented in sanircd and sanirc, to prove the extension path end to end. |
| M4 | Operators | OPER, KILL, server notices, config reload (including `CAP NEW`/`DEL`), connection and flood limits tuned. |
| Later | | Accounts, SASL, built-in services, persistence, `chathistory`, `draft/multiline`, `draft/read-marker`, `MONITOR`, WHOX, ban and invite exceptions, owner and admin ranks. |

**Status:** M1 is done. M0 is done except TLS and the config file (command-line flags for now). Per-IP
connection limits (M4) aren't there yet; the incoming flood limit is a simple fakelag (a burst of 10 lines,
then 2 per second).

## Open questions

1. **Vendor domain** for custom capabilities and tags. It must be a domain you control.
2. **Owner and admin ranks** now, or only with services? This document assumes later.
3. **Unicode nicks**: stay ASCII-only, or plan PRECIS casemapping from the start?
