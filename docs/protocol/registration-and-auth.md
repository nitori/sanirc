# Registration and Authentication

## Registration sequence

**P0.** On connect, the client:

1. Sends `CAP LS 302` (see [ircv3.md](ircv3.md)).
2. Sends `PASS <password>` if the login method uses a server password.
3. Sends `NICK <nick>` and `USER <username> 0 * :<realname>`.
4. Processes `CAP LS`, then sends `CAP REQ` for wanted capabilities and waits for `ACK`/`NAK`.
5. Runs SASL if it was negotiated and configured.
6. Sends `CAP END`.
7. On `001 RPL_WELCOME`, records the confirmed nick and the server name. On `005`, absorbs ISUPPORT.
8. After the MOTD (`376`) or no-MOTD (`422`), runs post-registration actions: login commands, connect
   commands, auto-join.

Servers that ignore CAP must still work. If no `CAP` reply arrives, registration simply proceeds.

## Identity

| Field | Scope | Priority |
|---|---|---|
| Primary nick | Global default, per-network override | P0 |
| Second and third alternative nicks | Global default, per-network override | P1 |
| Username (ident) | Global default, per-network override | P0 |
| Real name (gecos) | Global default, per-network override | P0 |

Defaults on first run come from the OS user name.

## Nick collisions

- `433 ERR_NICKNAMEINUSE` during registration: try the alternative nicks in order. After those, derive a
  nick, e.g. append `_` or digits, while respecting `NICKLEN`. **P0**
- `432 ERR_ERRONEUSNICKNAME`: report it clearly and ask the user for a new nick. Auto-mutation can't fix
  invalid characters. **P1**
- `437` (temporarily unavailable) and similar are treated like `433`. **P1**
- After registration, a failed `/nick` change only reports the error. **P0**
- Regain the primary nick: `/ghost <nick> [password]` asks services to disconnect a stale session using
  the nick, and the client switches to it afterwards. **P2**

## Login methods

The login method is set per network.

| Method | Priority | Behaviour |
|---|---|---|
| None | P0 | — |
| Server password | P0 | `PASS` before NICK/USER. Also used by bouncers and Twitch. |
| SASL PLAIN | P0 | Username (defaults to the nick) and password. |
| SASL EXTERNAL | P1 | Uses the network's client certificate (CertFP). |
| SASL SCRAM-SHA-256 | P1 | Salted challenge-response. The password is never sent. |
| SASL SCRAM-SHA-512 / SCRAM-SHA-1 | P2 | Same flow with different hashes. |
| NickServ via `/msg NickServ IDENTIFY` | P1 | Sent after registration. Auto-join waits for it (see below). |
| NickServ via `/NICKSERV` command | P2 | For servers that alias services commands. |
| QuakeNet Q challenge-auth (HMAC-SHA-256) | — | Network-specific legacy. Could become an extension. |
| Custom | P1 | Connect commands do the work. The password is available to them as a substitution variable. |
| Prompt for password at connect | P2 | Nothing is stored. Ask the user each time. |

### SASL details

- Request the `sasl` capability only if the login method is a SASL method. **P0**
- With CAP 302, the capability value lists the supported mechanisms. If it is present and doesn't include the
  configured mechanism, fail early with a clear message. **P1**
- Handle the responses (**P0**):
  - `903` success
  - `904` failure
  - `905` message too long
  - `906` aborted
  - `907` already authenticated
  - `908` mechanism list
- Split `AUTHENTICATE` payloads into 400-byte chunks. Send `+` for an empty payload or a final chunk of exactly 400 bytes. **P0**
- On SASL failure, a per-network option decides between (**P1**):
  - continuing registration unauthenticated, with a visible warning (default), or
  - disconnecting, which is safer for users who rely on cloaks.
- When the server sends `cap-notify` with `CAP NEW sasl` after registration, re-authenticate if configured. **P2**

## Post-registration

1. **Join delay.** When NickServ-message authentication is used, wait for confirmation, or until a
   configurable timeout (default a few seconds), before auto-joining. This ensures cloaks and
   registered-only channels work. **P1**
2. **Connect commands.** A per-network ordered list of commands (any client command, e.g. `/mode $nick +x`
   or `/msg HostServ ON`) runs after registration. **P1**
3. **Auto-join.** The per-network channel list, with optional keys, is joined in as few `JOIN` lines as the
   line length allows (keyed channels first). **P1**
4. **Rejoin.** After a reconnect, rejoin the channels that were open, using their stored keys. **P1**
5. **User modes.** Optionally request `+i` (invisible) and `+w` (wallops) after connecting. **P2**

## Secret storage

- Passwords (server, SASL, NickServ, proxy) are stored in the OS keyring/credential store by default. **P1**
- If no keyring is available, either store them in the config file with a clear warning, or prompt at
  connect. The user chooses. **P1**
- Passwords never appear in logs, the raw log view (redact `PASS`, `AUTHENTICATE` and `IDENTIFY` payloads),
  crash reports, or plugin-visible info, unless explicitly requested. **P0**
