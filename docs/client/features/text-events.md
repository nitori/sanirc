# Text Events

Every line the client prints, whether a message, join, error or anything else, is produced by a named
**text event**. An event has positional arguments, and a template that formats them into a display line.

Why this matters:
- **Consistency.** All output goes through one place.
- **Customisation.** Users can change how any event looks (P1).
- **Extensibility.** Plugins can intercept any event, change its arguments, or suppress it, and they can emit
  events themselves (see [plugins](../extensibility/plugins.md)).
- **Alerts.** Sounds and notifications can be attached per event.

## Template language

**P1.** The event model itself is **P0**, with fixed default templates.

| Code | Meaning |
|---|---|
| `$1` … `$9` | Event argument *n* |
| `$t` | Separator between the left column (nick) and the body |
| `%B` `%I` `%U` `%S` `%M` `%R` `%O` | Bold, italic, underline, strikethrough, monospace, reverse, reset |
| `%C<fg>[,<bg>]` | Colour from the palette |
| `%H` | Hidden text (copied but not drawn) |
| `%%` | Literal percent sign |

- Templates are validated on save. Reject references to arguments the event doesn't have.
- "Reset to default" for a single event, or for all of them.
- A live preview with sample arguments.
- Import/export of event template sets, as part of a theme.

## Per-event options

| Option | Priority |
|---|---|
| Template | P1 |
| Sound to play | P2 |
| Suppress entirely, while still logging | P2 |

## Event catalogue

These names are ours. The categories mirror what a full client must be able to print. Arguments are listed
in order.

### Connection
| Event | Arguments |
|---|---|
| Resolving | host |
| Connecting | host, ip, port |
| Connected | — |
| TLS established | protocol, cipher, cert subject, cert issuer, fingerprint |
| TLS certificate problem | reason, cert summary |
| Connection failed | error |
| Disconnected | reason |
| Reconnecting | delay, server |
| Stop connection | server |
| Ping timeout | seconds |
| STS upgrade | host, port |
| Server error | text |
| Killed | by, reason |

### Registration and capabilities
| Event | Arguments |
|---|---|
| Server welcome / server text | text |
| MOTD line / MOTD skipped | text |
| Capability list / request / ack / deleted | server, caps |
| SASL authenticating | user, mechanism |
| SASL result | success/failure, text |
| Nick in use (registration) | attempted nick, next nick |
| Nick erroneous | nick |
| Standard reply (FAIL/WARN/NOTE) | command, code, context, text |

### Messages
| Event | Arguments |
|---|---|
| Channel message | nick, text, mode prefix |
| Channel message (highlight) | nick, text, mode prefix |
| Channel action | nick, text, mode prefix |
| Channel action (highlight) | nick, text, mode prefix |
| Your message | nick, text, mode prefix |
| Your action | nick, text |
| Channel notice | nick, channel, text |
| Status message (`@#chan`) | nick, status target, text |
| Private message / private action | nick, text |
| Private message in query buffer / action in query buffer | nick, text |
| Message sent (to a target not shown in the current buffer) | target, text |
| Notice received | nick, text |
| Notice sent | target, text |
| Server notice | text, server |
| Wallops | nick, text |
| Reply (with parent context) | nick, text, parent nick, parent snippet |

### Channel membership and state
| Event | Arguments |
|---|---|
| You join | nick, channel, host |
| Join | nick, channel, host, account, real name |
| You part / part / part with reason | nick, host, channel, reason |
| Quit | nick, reason, host |
| You kicked / kick | kicker, target, channel, reason |
| Nick change / your nick change | old, new |
| Topic (on join) | channel, topic |
| Topic set by | channel, setter, time |
| Topic change | nick, topic, channel |
| Channel modes (on join) | channel, modes |
| Channel created | channel, time |
| Users on channel | channel, names |
| Invite received | channel, from nick, server |
| Invited other (invite-notify) | inviter, invitee, channel |
| You invited | nick, channel |
| Host change (chghost) | nick, new user, new host |
| Real name change (setname) | nick, real name |
| Account change | nick, account (or logged out) |

### Modes (human-readable)
One event per kind. Each takes the setter, the target or parameter, and the channel:
op / deop, halfop / dehalfop, voice / devoice, ban / unban, quiet / unquiet, exempt / remove exempt,
invite-exempt / remove, set key / remove key, set limit / remove limit, generic mode set/unset,
raw mode string (when raw display is on).

Own user modes (all of them, after a change of ours or asked with `/mode <nick>`, `221`): modes. **Done**
("Your user modes: +ix").

### Lists
| Event | Arguments |
|---|---|
| Ban list entry | channel, mask, set by, time |
| Channel list entry | channel, users, topic |
| Notify list header / entry / empty / count | nick, network, status |
| Ignore list header / entry / empty | mask, types |

### WHOIS
Name line, real host/IP, server, oper/special, idle (with sign-on time), channels, away, identified as,
authenticated (secure connection), certificate fingerprint, bot, end of WHOIS.

### Presence
Notify online / offline / away / back. Ignore added / changed / removed. Away status set / unset.

### CTCP
CTCP request received (generic, to channel), CTCP sent, CTCP reply received, ping reply with RTT.

### DCC
Offer received / sent, chat offer / connect / abort / failed, send connect / complete / failed / abort,
receive connect / complete / failed / abort / file open error, resume request, stall, timeout, rename,
malformed or invalid offer.

### Errors and misc
| Event | Arguments |
|---|---|
| Channel join error (full, invite-only, banned, bad key, registered-only, …) | channel, reason |
| Generic server error | numeric, text |
| No such nick/channel | target |
| Unknown command | command |
| Lag/ping reply | seconds |
| Process (exec) messages | text |
| Plugin message | plugin, text |
| Generic client message | text |
