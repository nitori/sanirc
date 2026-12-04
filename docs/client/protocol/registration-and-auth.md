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
| SASL EXTERNAL | P1 | Uses the network's client certificate (CertFP): `login = "sasl-external"` and `client_cert`. Sends `AUTHENTICATE +` (no authorization identity). "Disconnect if the login fails" applies as for PLAIN. Before the first EXTERNAL login, the certificate's fingerprint must be on the account: connect with it, log in another way, then Server → Add certificate to account (`/msg NickServ CERT ADD`, enabled when connected over TLS with a certificate). **Done.** |
| SASL SCRAM-SHA-256 | P1 | Salted challenge-response. The password is never sent. |
| SASL SCRAM-SHA-512 / SCRAM-SHA-1 | P2 | Same flow with different hashes. |
| NickServ via `/msg NickServ IDENTIFY` | P1 | `login = "nickserv"`: on the account's own nick the plain `IDENTIFY <password>` (euIRC's services accept the form with the account there but still enforce the nick); on another nick (ours was taken) `IDENTIFY <account> <password>`. The account defaults to the nick. Same account and password fields as SASL. Sent once NickServ has had its say (see below). |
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

1. **NickServ timing, no join delay.** With NickServ-message authentication, `IDENTIFY` is sent once
   NickServ has been quiet for 1.5 seconds after registration (each line from NickServ, like "This
   nickname is registered and protected", pushes it back), or after 10 seconds if NickServ says nothing.
   Sent earlier, before NickServ has set up its protection for the new connection, some services (seen on
   euIRC) accept the password but enforce the nick anyway a minute later. Auto-join doesn't wait for the
   login: services don't reliably confirm it (no `RPL_LOGGEDIN` on many networks), so channels may see us
   before it completes. Where cloaks or registered-only channels matter, SASL logs in during registration
   instead. Auto-join starts at the end of the MOTD (376/422), once ISUPPORT is known.
2. **Connect commands.** A per-network ordered list of commands (any client command, e.g. `/mode $nick +x`
   or `/msg HostServ ON`) runs after registration. **P1** **Done** (network settings → On connect): at the
   end of the MOTD, as if typed in the network's server buffer, `$nick` being the current nick; a line
   without `/` is sent as it is. The connection holds the auto-join until they've run
   (`hold_autojoin`, released by `ClientCommand::Autojoin`), so they come before any JOIN.
3. **Auto-join.** The per-network channel list, with optional keys, is joined in as few `JOIN` lines as the
   line length allows (keyed channels first). **P1**
4. **Rejoin.** After a reconnect, rejoin the channels that were open, using their stored keys. **P1**
5. **User modes.** Optionally request `+i` (invisible) and `+w` (wallops) after connecting. **P2** **Done**
   as one field per network (On connect → User modes, e.g. `+iw` or `-x`), sent as `MODE <nick> …` at the
   end of the MOTD, before the connect commands and the auto-join. Changing them while connected is done: toggles for `+x` (where the server's `004` lists it) and `+i` in
   the Server menu, the server buffer's menu and the [status strip](../features/input.md#the-status-strip).
6. **Own host.** Known from registration on: the `nick!user@host` at the end of `001`, from `900` and `396`,
   later from CHGHOST, so long messages are split for the real prefix before any JOIN. **Done.**

## Secret storage

- Passwords (server, SASL, NickServ, IRC operator, proxy) are stored in the OS keyring/credential store by default. **P1**
- **IRC operator login:** a network can keep an operator name (`oper_name` in `networks.toml`) and its password
  (keyring), set in the network editor's Login tab. "Become operator" in the Server menu and the server buffer's
  context menu sends `OPER` with them, and is disabled offline, without a saved login, or once an operator.
  `/oper` without arguments does the same; with arguments it's passed through. The password is hidden in the
  raw log, also where it appears outside the OPER line. Done.
- If no keyring is available, either store them in the config file with a clear warning, or prompt at
  connect. The user chooses. **P1**
- Passwords never appear in logs, the raw log view (redact `PASS`, `OPER`, `AUTHENTICATE` and `IDENTIFY` payloads),
  crash reports, or plugin-visible info, unless explicitly requested. **P0** Two layers: commands that
  carry a password have their arguments hidden (`PASS`, `OPER`'s password, `AUTHENTICATE`, NickServ `IDENTIFY`, `REGISTER`,
  `SET PASSWORD`, `GHOST`, …, also to a misspelled `nickserver`); and each connection knows its secrets
  (configured passwords, passwords seen in such commands, passwords NickServ announces as "Your password
  is …") and hides them wherever they appear, e.g. typed into the wrong window.
