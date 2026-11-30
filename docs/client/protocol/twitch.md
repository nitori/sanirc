# Twitch Chat Support

Twitch chat runs on an IRC-based protocol with heavy extensions. It is non-standard in many ways, and
many features have moved to Twitch's HTTP API (Helix). sanirc supports Twitch as a first-class
**network profile**: a set of behaviours that is switched on for Twitch connections and isolated from the
generic IRC code paths.

Core chat is **P1**. Extras are **P2**.

> Twitch changes its chat platform fairly often. Everything below reflects our understanding at the time of
> writing. Each item must be checked against Twitch's current developer documentation and real traffic
> before it is implemented. Recorded sessions make good test fixtures.

## Network profile

- A network entry has a **profile**: `generic` (default) or `twitch`. The preset Twitch network sets it.
  The profile is auto-suggested when the server host is `irc.chat.twitch.tv`. **P1**
- The profile enables the behaviours in this document and disables generic behaviours that don't apply.
  For example: no SASL, no NickServ, no WHO/WHOIS polling, no MONITOR/ISON notify, no CTCP replies
  except ACTION, and no DCC.
- All Twitch logic lives behind the profile. The generic protocol core only needs a way to pass tags and
  unknown commands through, which it already has (see [ircv3](ircv3.md#message-tags)).

## Connection and login

| Feature | Priority | Notes |
|---|---|---|
| Endpoint `irc.chat.twitch.tv`, TLS port 6697 | P1 | Plaintext 6667 exists but shouldn't be offered by default. |
| OAuth token login: `PASS oauth:<token>` + `NICK <login>` | P1 | The nick must be the lowercase login name. The token is stored in the keyring like any password. |
| Paste-a-token setup | P1 | The simplest flow: the user generates a token elsewhere and pastes it. |
| Setup wizard | P1 | A guided setup: login, remote media choice, channels. See [forms](../configuration/forms.md#example-twitch-setup-wizard). |
| Built-in OAuth **device code flow** | P2 | A proper desktop login with no token pasting, in the system browser (see [OAuth](../configuration/forms.md#oauth-via-the-system-browser)). Needs a registered Twitch application client ID for sanirc. Request only the scopes needed (chat read/write, plus moderation scopes if those features are enabled). Refresh expired tokens automatically. |
| Anonymous read-only login (`justinfan<digits>` nick, no real token) | P2 | Lurk without an account. Sending is disabled in the UI. |
| Request caps `twitch.tv/tags`, `twitch.tv/commands`, `twitch.tv/membership` | P1 | Twitch's CAP handling has historically been non-standard (e.g. not listing caps properly in `CAP LS`), so request these directly when the profile is active. Treat each ACK independently. |
| Handle the `RECONNECT` command | P1 | Twitch asks clients to reconnect, e.g. during server maintenance. Reconnect promptly and rejoin channels, without the usual reconnect delay. |
| Respond to `PING :tmi.twitch.tv` | P0 | Same as generic. |

## Channels and membership

- Channels are `#<broadcaster login>`, lowercase. `/join somestreamer` should add the `#`. **P1**
- **The user list is unreliable on Twitch** (**P1**):
  - Membership JOIN/PART events arrive batched and delayed.
  - NAMES is incomplete or absent for large channels.
  - The UI should label the list as approximate ("chatters seen"). The list should fill in from people who
    actually speak, not only from JOIN.
- Joins are rate-limited by Twitch. When auto-joining many channels, pace the JOINs (see [rate limits](#rate-limits)). **P1**

## Message tags we use

On `PRIVMSG`, `USERNOTICE`, `USERSTATE`, `GLOBALUSERSTATE` and `ROOMSTATE`:

| Tag | Use | Pri |
|---|---|---|
| `display-name` | Show this instead of the login nick. If it differs from the login by more than letter case (e.g. a localised name), show `Display (login)`. | P1 |
| `color` | The user's chosen name colour. If empty, fall back to the normal nick colour. Adjust the brightness when contrast against the theme is too low. | P1 |
| `emotes` | Emote positions in the message (see [Emotes](#emotes)) | P1 |
| `badges`, `badge-info` | Badges such as broadcaster, moderator, VIP, subscriber (with months) | P1 (text) / P2 (images) |
| `id` | Message id: the `msgid` equivalent, used for deletes and replies | P1 |
| `tmi-sent-ts` | Server timestamp in ms. Use it as the line time, like `server-time`. | P1 |
| `user-id`, `room-id` | Stable numeric ids. Login names can change. | P1 |
| `mod`, `subscriber`, `vip`, `turbo`, `user-type` | Role flags. Prefer `badges` when present. | P1 |
| `bits` | The message is a cheer. Highlight it and show the bit amount. | P2 |
| `first-msg`, `returning-chatter` | Mark first-time chatters, as the official client does | P2 |
| `reply-parent-msg-id`, `reply-parent-user-login`, `reply-parent-display-name`, `reply-parent-msg-body`, `reply-thread-parent-msg-id` | Show reply context | P2 |
| `emote-only` (per message) | Optional styling | P2 |
| `source-room-id`, `source-id` (shared chat) | Mark messages that come from another channel's shared chat session | P2 |
| `system-msg` (on USERNOTICE) | Human-readable text for subs, raids and similar | P1 |
| `msg-id` (on NOTICE / USERNOTICE) | A machine-readable kind | P1 |

## Twitch commands from the server

| Command | Meaning | Handling | Pri |
|---|---|---|---|
| `CLEARCHAT #chan :user` | The user was timed out (`ban-duration` tag) or banned | Grey out or hide that user's recent messages (setting). Print "user was timed out for N s" or "user was banned". | P1 |
| `CLEARCHAT #chan` (no user) | Chat cleared by a moderator | Print a notice. Optionally grey out the existing buffer. Never delete the local log. | P1 |
| `CLEARMSG` (`target-msg-id`, `login`) | A single message was deleted | Strike through or hide that message by id (setting). | P1 |
| `ROOMSTATE` | Room modes: emote-only, followers-only (minutes), r9k/unique, slow (seconds), subs-only | Show them like channel modes. Warn in the input when a mode will reject our message, e.g. slow-mode countdown or subs-only. | P1 |
| `USERSTATE` | Our own badges, colour and emote sets in a channel. Also sent after each of our messages. | Track our own role per channel (it affects rate limits). Render our own messages with our badges and colour. | P1 |
| `GLOBALUSERSTATE` | Our global identity after login | Store user-id, display name, colour and emote sets. | P1 |
| `USERNOTICE` | Subs, resubs, gift subs, raids, announcements, milestones, … | Render as a distinct event using `system-msg` plus the optional user message. Each `msg-id` kind can be filtered. Announcements are highlighted. | P1 |
| `NOTICE` with `msg-id` | Errors and info, e.g. rate-limited, duplicate message, slow mode, banned, channel suspended | Map common `msg-id`s to clear messages. Show unknown ones as text. | P1 |
| `WHISPER` | An incoming whisper | Show in a query-like buffer, marked as a whisper. | P2 |
| `HOSTTARGET` | Legacy hosting | Ignore (deprecated by Twitch). | — |

## Emotes

**P1** for native Twitch emotes. Third-party emotes are P2.

- **Parsing the `emotes` tag:** the format is `id:start-end,start-end/id:start-end`. The positions are
  **character offsets into the message text**, which we believe are Unicode code point indices, not bytes
  or UTF-16 units. This must be verified with messages that contain non-BMP emoji before and between
  emotes. Out-of-range or overlapping positions must be ignored safely.
- **Rendering:** replace the emote's text span with an inline image, sized to the line height, with the emote
  name as alt text, tooltip and copy text. Copying a line yields the original text.
- **Images:** fetched from Twitch's emote CDN by id, with a format (static/animated), a theme (light/dark)
  and a scale. Cache them in memory and on disk with an expiry.
  - Emote and badge images load only if the network's **remote media** setting is on (see
    [inline media](../features/search-and-urls.md#inline-media)). When it is off, emotes and badges are
    shown as text.
  - The Twitch preset sets remote media **on by default**. Two reasons:
    - The emote and badge CDNs are Twitch's own, so they learn nothing the chat connection hasn't already
      told Twitch.
    - The image URLs are **built by the client** from a fixed CDN host template and the emote id from the tag.
      They are never taken from message text, so chat content cannot direct a fetch elsewhere. Emote ids
      are validated (`[A-Za-z0-9_]`) before they go into a URL.

    The
    [setup wizard](../configuration/forms.md#example-twitch-setup-wizard) shows this as a pre-checked
    checkbox the user can untick.
- **Animated emotes:** a setting chooses between animate always, on hover, or never. **P2**
- **Own messages:** Twitch only tags emotes on messages it sends to us. For our own messages (echoed via
  `USERSTATE`, without positions), match words against the emote sets we own from `USERSTATE`/`GLOBALUSERSTATE`.
  This needs the emote-set contents from Helix. **P2**
- **Emote picker and completion:** complete `Kappa<Tab>` style names from available emotes and offer a
  picker. Needs Helix for the emote lists. **P2**
- **Third-party emotes** (BetterTTV, FrankerFaceZ, 7TV): an additional opt-in per provider and network, on top of remote media. Load the global and per-channel
  emote sets from each provider's public API, then replace whole-word matches in incoming messages. Native
  Twitch emotes take precedence. **P2**

## Badges

- **Text badges (P1):** show a compact marker per badge, e.g. a broadcaster, mod, VIP or sub symbol with months
  from `badge-info`. This works without any API access.
- **Image badges (P2):** global and channel badge images come from the Helix API, which requires an app or
  user token. Cache them per channel and fall back to text badges.
- Badges also drive the user list ranks: broadcaster > moderator > VIP > subscriber > viewer. Map them onto
  the generic prefix/rank model so sorting and filtering work unchanged.

## Sending

| Feature | Priority | Notes |
|---|---|---|
| Normal messages and `/me` | P1 | ACTION works as usual. |
| Message length limit of 500 characters | P1 | Twitch's limit is in characters, not bytes. Show it in the input length indicator. Split or refuse longer messages (setting). |
| Duplicate message protection | P1 | Twitch rejects an identical message sent again within a short window. Optionally append an invisible variation, or warn instead. |
| Replies: send `@reply-parent-msg-id=<id>` with PRIVMSG | P2 | Integrates with the generic [reply](../features/input.md#replies) UI. |
| Respect slow mode, followers-only and subs-only before sending | P1 | Use ROOMSTATE and our own role from USERSTATE. Mods and the broadcaster are exempt. |
| Whisper sending | — | No longer possible over IRC. It would require Helix. |

## Rate limits

**P1.** Use a Twitch-specific throttle profile instead of the generic token bucket:

- Messages: about 20 per 30 s per user normally, and about 100 per 30 s in channels where we are moderator or
  broadcaster. The limit is tracked per channel using our role from USERSTATE.
- Joins: about 20 per 10 s.
- Treat these numbers as configurable defaults to be verified. Exceeding them can get the account
  temporarily locked out of chat.

## Moderation

Since 2023, Twitch no longer accepts moderation commands typed as chat messages (`/ban`, `/timeout`,
`/mod`, `/color`, …). They must go through the Helix API with the right OAuth scopes.

- **P2:** an optional Helix integration (requires the OAuth device flow) that implements `/ban`, `/unban`,
  `/timeout <user> <secs>`, `/delete <msgid>`, `/clear`, `/slow`, `/followers`, `/subscribers`,
  `/emoteonly`, `/uniquechat`, `/announce`, `/mod`, `/vip`, `/color`, `/raid` as client commands.
  Without Helix, these commands print an explanation instead of sending a useless PRIVMSG.
- Nick actions (see [custom actions](../features/custom-actions.md#nick-actions)) get Twitch-specific defaults:
  timeout 1 min / 10 min / 1 h, ban, delete message, open the user's channel page.

## Other Twitch extras

| Feature | Priority |
|---|---|
| Cheer (bits) rendering with cheermote images (needs Helix) | P2 |
| Channel point redemption highlights (`custom-reward-id`, `msg-id=highlighted-message`) | P2 |
| Shared chat: indicate the originating channel | P2 |
| A "stream live / offline" indicator per channel (needs Helix or EventSub) | P2 |
| Open a channel's stream page in the browser | P2 |
| Hide `USERNOTICE` kinds by type (e.g. hide gift-sub spam) | P2 |
| Highlight messages that mention our display name as well as our login | P1 |
| Channel buffer title shows the stream title or category (needs Helix) | P2 |

## Out of scope

- Video playback.
- Twitch's WebSocket chat endpoint. The TCP/TLS endpoint is enough for a desktop client.
- EventSub-based chat (the newer non-IRC chat API). Revisit if Twitch deprecates IRC chat.
