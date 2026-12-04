# Connection Management

This document covers everything between "open a socket" and "the server says goodbye": transport, security,
liveness, reconnection, rate limiting and character encoding. Registration and login are covered in
[registration-and-auth.md](registration-and-auth.md).

## Transport

| Feature | Priority | Notes |
|---|---|---|
| Plain TCP | P0 | Opt-in. Default port 6667. |
| TLS | P0 | **Default.** Default port 6697. Validate against the system trust store. Support TLS 1.2+. |
| IPv4 and IPv6 | P0 | Try every resolved address in order (happy-eyeballs style is P2). |
| Multiple simultaneous connections | P0 | Each network connection is independent. A failure on one must not affect another. |
| Bind to local address | P2 | Choose the source address or interface for outgoing connections (setting `net.bind_host`). |
| Accept invalid certificate | P1 | A per-network opt-in. The connection view must clearly show that it is unverified. Show certificate details (subject, issuer, fingerprint, validity) when validation fails. |
| Certificate pinning by fingerprint | P2 | Lets a user trust a self-signed server certificate without disabling validation entirely. |
| Client certificates (CertFP) | P1 | Used for SASL EXTERNAL or NickServ CertFP, sent in the TLS handshake (never on plain TCP). **Done**, as an app-wide library that networks pick from (`client_cert` = a library id); see below. |

### Client certificates

Settings → Certificates lists the library (`certs.toml`): each entry's name, kind, fingerprint (SHA-256 of
the DER certificate, shown as `AA:BB:…`, copied as the lowercase hex servers use) and the networks using it.

- **Generate…** asks for a name (default: the nick) and makes an ECDSA P-256 key with a self-signed
  certificate (CN = the name). The PEM (certificate and key) goes into the password store in use, like a
  password (`SecretKind::ClientCert`, keyed by the entry's id), and moves with it between stores. A locked
  store is unlocked first.
- **Add file…** picks a PEM file holding the certificate and its key. It stays where it is and is read at
  each connect; the key must match the certificate.
- **Rename** changes only the shown name. **Delete** is refused while a network uses the certificate; for a
  generated one it deletes the key from the password store (servers won't recognise it again), for a file it
  only removes the entry.
- Changes take effect at once (the page has no Save).

Each network picks one (or none) on its Login tab. At connect the PEM is loaded and checked; a missing
entry, file or stored key is reported like a missing password, and a network with a certificate waits for
the password store to be unlocked.

## Strict Transport Security (STS)

**P1.**

- When a server on a plaintext connection advertises the `sts` capability with a `port=` value, disconnect
  and reconnect with TLS on that port.
- When a server on a TLS connection advertises `sts` with `duration=`, store a policy for that hostname
  that lasts for the given duration. Each later advertisement refreshes it. `duration=0` removes the policy.
- When a policy exists, plaintext connections to that host are upgraded automatically, even if the user
  configured plaintext.
- Policies are persisted across restarts (see [storage](../configuration/storage.md)).
- If the TLS upgrade fails while a policy is active, do **not** fall back to plaintext.

## Server selection and rotation

- A network has an ordered list of servers. Connecting tries the selected (or first) server. **P0**
- If a connection fails, try the next server in the list, wrapping around. **P1**
- Option: keep cycling through servers until one connects. Without it, give up after a single pass. **P1**
- Ad-hoc connections (`/server host [port]`) without a configured network are allowed. **P0** The network name
  is learned later from ISUPPORT `NETWORK`.

## Proxies

**P2.**

| Type | Notes |
|---|---|
| SOCKS5 | With optional username/password auth. Hostname resolution should happen **remotely** so that Tor works. |
| SOCKS4 / 4a | 4a for remote DNS. |
| HTTP CONNECT | With optional Basic auth. |
| System / auto | Use the OS proxy configuration where it can be detected. |

- Global proxy configuration, plus a per-network "use proxy" toggle. A `-noproxy` flag on `/server` bypasses it.
- Scope option: proxy all connections, IRC connections only, or DCC only.
- Wingate (telnet-style gateway): **—**.

## Liveness and lag

- Answer server `PING` with `PONG` immediately, before any queued output. **P0**
- **Lag meter (P1).** Periodically send a `PING` with a unique token and measure the round trip when the
  matching `PONG` arrives. Expose the current lag in the UI. Allow a manual "lag check" command.
- **Ping timeout (P0).** If nothing has been received for N seconds (default 60 to 120), treat the connection
  as dead and disconnect with a "ping timeout" event. Configurable.
- **TCP keepalive (P2).** Configurable idle, interval and probe count.

## Disconnection and reconnection

| Feature | Priority |
|---|---|
| Auto-reconnect after an unexpected disconnect | P1 |
| Configurable reconnect delay. Exponential backoff with a cap is P2. | P1 |
| Auto-reconnect also when the *initial* connect fails | P1 |
| Rejoin previously joined channels after reconnecting, using stored keys | P1 |
| Auto-rejoin after being kicked, with a short delay (off by default) | P2 |
| Manual `/reconnect` for the current network, or for all networks | P0 |
| Manual `/disconnect`, which must not trigger auto-reconnect | P0 |
| No auto-reconnect after a ban (`465 ERR_YOUREBANNEDCREEP`, e.g. a K-line or DNSBL hit): say so, `/reconnect` tries again | P1 |
| `/quit [reason]` sends a QUIT with a reason (default reason configurable) and waits briefly for the server to close | P0 |
| Detect network changes and OS sleep/wake, then check liveness and reconnect promptly | P2 |

A user-initiated disconnect must always suppress auto-reconnect. A server `ERROR` or a socket error must not,
unless the server sent `465` first: retrying a ban is refused again, and some networks answer repeated attempts
with a longer ban.

## Outgoing rate limiting (flood protection)

Servers disconnect clients that send too fast, so outgoing lines go through a **send queue**:

- A token-bucket limiter. The defaults should match common ircd tolerances (a burst of ~5 lines, then about one line every 2 s, with byte-based weighting). **P0**
- `PONG` and `QUIT` bypass the queue. **P0**
- Registration (everything before `001`: CAP, PASS, NICK, USER, AUTHENTICATE) bypasses the queue and doesn't
  use up the burst. It is a handful of lines servers expect at once, and SASL needs several round trips that
  pacing would only slow down; the full burst is left for the autojoin. **P0**
- The user can turn throttling off per network, e.g. for a bouncer on localhost. **P1**
- Show the queue length in the UI when it is non-empty. **P2**
- A command flushes (discards) the pending queue. **P1**
- Pasting many lines must not lock up the UI. The queue drains asynchronously. **P0**

## Wire format: bytes, not text

IRC has no defined character encoding. On the wire, a message is an arbitrary sequence of **octets**,
except NUL (`0x00`), CR (`0x0D`) and LF (`0x0A`), terminated by a line ending. The protocol layer must
treat it that way. **P0**

### Framing (incoming)

- Normalise line endings **before** splitting. `\r\n`, a bare `\n` and a bare `\r` all end a line. Some
  servers and bouncers send non-standard endings.
- Ignore empty lines produced by normalisation (e.g. a `\r\n` seen as `\r` + `\n`).
- NUL bytes inside a line are not valid. Strip them (or truncate the line at the NUL) and continue. Never drop
  the connection over one bad line.
- Keep a hard cap on the size of a line still being received (e.g. 8 KiB, or 4 KiB + 8 KiB for tags). If a
  peer never sends a terminator, discard the excess instead of growing memory without bound.

### Parsing on bytes

- Split the message structure — tags, source, command, parameters — on the ASCII delimiters (`@`, `:`, space)
  while still at byte level. Every delimiter is ASCII, so this is safe whatever encoding the payload uses.
- Parameters stay **raw bytes** in the parsed message. Decoding to text happens later, at the point where
  something needs a string (display, highlight matching, plugins), and it uses the connection's encoding
  rules (see [Character encoding](#character-encoding)).
- Message **tags** are UTF-8 by specification and may be decoded at parse time, lossily when invalid.
- The parser must never panic on any byte input. This makes it a prime target for fuzzing.

### Identities stay as bytes

- Nicks, channel names and other identifiers are stored as their **original bytes** alongside a decoded
  display form. When we send them back, e.g. PART for a channel whose name is Latin-1, we use the original
  bytes, so the round trip is exact even if decoding was lossy.
- Casemapping (`ascii`, `rfc1459`) operates on bytes. It only folds ASCII-range octets, so it is independent
  of the payload encoding.

### Serialisation (outgoing)

- Encode text with the connection's send encoding (UTF-8 by default).
- **Reject or sanitise CR, LF and NUL** in any parameter before sending. This is a hard security
  requirement, because it prevents command injection, e.g. through a pasted string or a plugin argument.
  Text with newlines is split into separate messages at the input layer (see
  [input — multi-line paste](../features/input.md#multi-line-paste)). It is never embedded.
- Only the last parameter may contain spaces or start with `:`. Serialisation must enforce this rather than trust callers.
- Always terminate with `\r\n`.

## Line length and splitting

- An IRC line is at most 512 **bytes** including CRLF, plus a separate allowance for tags. All length
  budgets are counted in encoded bytes, never in characters. **P0**
- Outgoing PRIVMSG/NOTICE text that would exceed the limit is split into several messages. **P0**
  - The budget accounts for the server-added prefix `:nick!user@host `. Use the known own hostmask, or a
    conservative estimate if it isn't known.
  - Split at whitespace when possible, and never in the middle of a UTF-8 sequence.
  - Formatting state (colour, bold) should be carried over to the continuation. **P2**
- If the server advertises a larger limit (e.g. `LINELEN`), use it. **P2**

## Character encoding

Because the wire format is bytes, encoding is a **per-connection decoding policy** applied when text is
needed, not a property of the protocol.

- UTF-8 is the default for sending and receiving. **P0**
- Decoding is done **per parameter**, not per line. One line can mix a UTF-8 nick with a Latin-1 message. **P1**
- Incoming bytes that are not valid UTF-8 are decoded with a per-network **fallback encoding**
  (default: Windows-1252 / Latin-1). Decoding must never fail or drop the line. Until the fallback exists,
  lossy UTF-8 (U+FFFD) is acceptable. **P1**
- A per-network setting can force a legacy encoding for sending as well, e.g. ISO-8859-x or KOI8-R. **P2**
- `/charset [name]` shows or changes the encoding for the current connection. **P2**
- **`UTF8ONLY` (P1).** This is an IRCv3 ISUPPORT token, not a CAP. A server that advertises it guarantees it
  only relays valid UTF-8, and it may reject invalid input with `FAIL <command> INVALID_UTF8`. When it is present:
  - always send UTF-8, ignoring any per-network legacy send encoding, and tell the user once if the
    configured encoding was overridden;
  - skip the fallback decoder, since incoming text is UTF-8 by guarantee, but still decode lossily as a safety net;
  - show `INVALID_UTF8` failures as a clear error on the affected buffer.
- Even without `UTF8ONLY`, sanirc itself only *produces* UTF-8 unless the user configured a legacy send
  encoding for that network. Legacy encodings are a decoding concern first.

## Ident server

**P2.**

- An optional built-in ident (RFC 1413) responder that answers with the configured username for our own
  outgoing connections only. Off by default.
- Configurable port (default 113). Binding below 1024 may require privileges, so fail gracefully.

## Connection status events

The UI and plugins must be able to observe: resolving, connecting (host, IP, port), TLS handshake
result (with certificate summary), connected, registered, disconnected (with reason), connection failed
(with error), reconnect scheduled (with delay), and STS upgrade. See [text-events](../features/text-events.md).
