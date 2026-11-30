# Presence: Away Status and Notify List

## Own away status

| Feature | Priority |
|---|---|
| `/away [reason]` sets away on the current connection. The reason defaults to a global setting. | P1 |
| `/back` clears away | P1 |
| Option to apply away/back to **all** connections at once | P1 |
| Clear away automatically when we send a message (setting) | P2 |
| Auto-away after *N* minutes of system or app idle, and auto-back on activity | P2 |
| Show the away state clearly in the UI | P1 |
| Re-apply away after a reconnect | P1 |
| Respect `AWAYLEN`. Warn if the reason will be truncated. | P2 |

## Other users' away status

| Feature | Priority |
|---|---|
| Track away state via `away-notify` | P1 |
| Without `away-notify`, poll with `WHO` (or WHOX) for channels below a size threshold, at a modest interval | P2 |
| Show the away state in the user list, the query buffer header and WHOIS | P1 |
| `301` away replies: show only once per user until their away message changes, instead of on every message (setting) | P1 |

## Notify list (friends)

**P1.** Users can track when chosen nicks come online or go offline.

- An entry is a nick, optionally restricted to specific networks (default: all).
- Mechanism, chosen per connection by what the server supports:
  1. **MONITOR** (`MONITOR +/-`, numerics 730–734). Respect the `MONITOR=<limit>` value.
  2. **WATCH** (`WATCH +/-nick`, numerics 600–607).
  3. **ISON** polling at a configurable interval (default 30–60 s), as a fallback.
- With `extended-monitor`, monitored users' away, account and host changes are also delivered. **P2**
- Events: online, offline, away and back (when known).
- Optional WHOIS when someone comes online. **P2**
- A notify list view with the nick, network, online status, last seen online and last seen offline. Actions: query, WHOIS, remove. **P1**
- Notify entries can trigger desktop notifications (setting per entry or global). **P2**
- `/notify` with no arguments prints the list. `/notify nick` toggles membership. **P1**

**Status:** done, except WATCH (servers without MONITOR are polled with ISON every 30 s), away/back, the
optional WHOIS and desktop notifications.
- The list is `notify.toml` (`[[notify]] nick = …`, optional `networks = […]`).
- The view is View → Notify list…. It shows nick, network, and online/offline with the time of the change and
  the host. Actions are Query, WHOIS and Remove. Its add field adds a nick for all networks, or only the
  current one.
- The nick menu has "Add to notify list" / "Remove from notify list".
- Online and offline lines go to the server buffer. A first "offline" after connecting isn't shown.
- The state is kept in memory per connection.
