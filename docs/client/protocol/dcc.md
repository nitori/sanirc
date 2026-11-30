# DCC (Direct Client-to-Client)

DCC is **P2** overall. It is useful but rarely essential, and it brings real security and NAT complexity.
Ship it after the core is solid.

## Variants

| Variant | Priority | Description |
|---|---|---|
| DCC SEND / receive | P2 | Peer-to-peer file transfer. The sender listens and the receiver connects. |
| Passive (reverse) DCC SEND | P2 | The receiver listens and the sender connects. Works when the sender is behind NAT. Uses a token. |
| DCC RESUME / ACCEPT | P2 | Continue a partial download from an offset. |
| DCC CHAT | P2 | A direct, unlogged-by-server chat. It appears as a query-like buffer (target prefixed with `=`). |
| Passive DCC CHAT | P2 | Like passive SEND. |
| Secure DCC (SDCC, TLS over DCC) | — | Poorly interoperable. |

## Networking

- Configurable listen **port range**, for routers with port forwarding. **P2**
- The **external IP** advertised in offers can come from (**P2**):
  - a manual setting,
  - automatic detection from the server's view of us (the address in `001`/`USERHOST`), or
  - the local interface address.
- IPv6 offers. **P2**
- Proxies apply to DCC according to the proxy scope setting (see [connection](../protocol/connection.md#proxies)).

## Transfer behaviour

| Setting / behaviour | Priority |
|---|---|
| Download directory, plus an optional separate "completed" directory | P2 |
| Prefix saved filenames with the sender's nick (optional) | P2 |
| Replace spaces in outgoing filenames (some clients choke on them) | P2 |
| Permissions for received files (Unix) | P2 |
| Per-transfer and global speed limits (send and receive, bytes/s) | P2 |
| Offer timeout, and stall timeout for transfers that stop progressing | P2 |
| Auto-resume when a partial file exists | P2 |
| Remove finished or failed transfers from the list automatically (optional) | P2 |
| Show a SHA-256 checksum of a finished file (optional) | P2 |

## Accepting offers

- Incoming offers default to **ask**. Options: ask, auto-accept, auto-reject. Set separately for files and for chats. **P2**
- Auto-accept should be restricted to nicks on the notify list or matching masks. **P2**
- Offers from ignored users (DCC ignore type) are dropped silently. **P2**

## Security requirements

- **Sanitise filenames.** Strip path separators, reject `..`, leading dots and control characters, and refuse
  device names on Windows.
- Never overwrite an existing file without consent. Rename instead (`file(1).ext`).
- Validate the offered IP. Warn about offers pointing at private or loopback addresses from remote users,
  which can be used for port-scanning or SSRF.
- Enforce an optional maximum file size for auto-accept.
- Bind listeners only for the duration of an offer.

## Transfer list

A list of all DCC transfers and chats with: direction, nick, file name, size, progress, speed, ETA, and
status (waiting, connecting, active, done, failed, aborted). Actions: accept, resume, abort, open file, open
containing folder, retry.

## Commands

```
/dcc send [-maxcps=N] <nick> [file]    offer a file (prompts for a file if omitted)
/dcc psend [-maxcps=N] <nick> [file]   passive offer
/dcc get <nick> [file]                 accept a pending offer
/dcc chat <nick>                       offer a DCC chat
/dcc pchat <nick>                      passive chat offer
/dcc list                              print transfers
/dcc close <send|get|chat> <nick> [file]
/send <nick> [file]                    short alias for /dcc send
```
