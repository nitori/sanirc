# CTCP (Client-To-Client Protocol)

A CTCP message is a PRIVMSG (request) or NOTICE (reply) whose text is wrapped in `\x01`. The closing
`\x01` is optional when parsing.

## Supported CTCPs

| CTCP | Priority | Behaviour |
|---|---|---|
| `ACTION` | P0 | `/me`. Shown as an action line ("* alice waves"). Not a request, so no reply. |
| `VERSION` | P1 | Reply with the client name and version. A privacy setting decides between a full reply (name, version, OS), a minimal reply (name only), and no reply. **Done:** full is the default, "sanirc 0.1 (Windows)": major.minor only, so a patch release fixing a known weakness isn't advertised. |
| `PING` | P1 | Echo the argument back unchanged. Our own `/ping nick` sends a timestamp and shows the round-trip time when the reply arrives. **Done** (the echo is cut at 300 bytes). |
| `TIME` | P2 | Reply with local time (RFC 2822 or ISO 8601). It can be disabled for privacy. **Done:** ISO 8601 with the offset, off by default. |
| `CLIENTINFO` | P2 | List the CTCPs we answer. **Done.** |
| `SOURCE` | P2 | The project URL. |
| `USERINFO`, `FINGER` | — | Legacy. No reply. |
| `DCC` | P2 | Hand off to [DCC](dcc.md). |
| `SOUND` | — | Legacy "play a sound file". Display only, never play. |

## Custom replies

**P2.**

- Users can define custom reply commands per CTCP name. These override or extend the built-ins.
- Replies use the [user command](../features/commands.md#user-commands) substitution syntax, plus a code
  for the requesting nick.

## Display

- Incoming CTCP requests are shown as their own event ("Received a CTCP VERSION from alice"), in the current
  buffer or the server buffer. **P1**
- CTCP replies are shown as their own event, e.g. "alice: VERSION SomeClient 1.0". **P1**
- CTCPs sent to a channel are shown in that channel. **P1**
- Unknown CTCPs are displayed but not answered. **P1**
- **Done.** Requests show in the sender's query if it is open, otherwise in the current buffer; replies follow
  `display.reply_target`. What we send shows as ">bob< CTCP PING …" (from the echo with `echo-message`).
  With `echo-message` the server echoes our answers back too (unlabeled, since nothing waits for them); those
  echoes aren't shown.

## Commands

- `/ctcp <target> <command> [args]` sends a request. **P1**
- `/nctcp <target> <command> [args]` sends a CTCP reply (NOTICE). **P2**
- `/ping <target>` sends a CTCP PING and reports the RTT. **P1**
- **Done**, all three. `/ping #channel` reports each member's reply ("Ping reply from bob: 0.123 s"). A ping
  counts replies for 2 minutes.

## Safety

- **Flood protection (P1).** If more than *N* CTCP requests arrive within *T* seconds (defaults 5 / 30 s),
  stop answering for a cooldown period and print a single warning.
  - **Done.** The cooldown is *T* seconds as well. The warning goes to the server buffer. The requests are
    still shown.
- Replies always go through the normal send queue, so bursts of requests cannot get us disconnected.
- **Settings:** Settings → Privacy holds the VERSION and TIME answers and the flood limits.
- **Where:** the protocol core answers (`sanirc-client`, `ctcp.rs`), so the headless client answers too.
- CTCPs from ignored users are dropped, according to the CTCP ignore type. See [ignore](../features/ignore-and-flood.md).
