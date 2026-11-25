# Roadmap

Milestones group features into shippable steps. The order matters more than the dates. Each milestone should
end in something runnable.

## M0: Protocol core (headless)

- A sans-IO protocol core (see [ADR 0001](../decisions/0001-sans-io-protocol-core.md)), plus a socket/TLS driver.
- Byte-level framing (normalise CR/LF) and parsing. Parse and serialise IRC messages, including tags, with
  escaping and the 512-byte line limit. Fuzz the parser.
- TCP and TLS connection, with certificate validation.
- Registration: CAP LS 302, NICK/USER, PASS, CAP END.
- PING/PONG and a basic ping timeout.
- ISUPPORT parsing: CASEMAPPING, CHANTYPES, PREFIX, CHANMODES, NETWORK.
- Channel and user state tracking from JOIN/PART/QUIT/KICK/NICK/MODE/NAMES/TOPIC.
- A test harness that feeds recorded server lines and asserts on the resulting state and events.

## M1: First chat (P0 UI)

- One window with a buffer list, a scrollback view, an input line and a user list.
- Server, channel and query buffers.
- Built-in commands: JOIN, PART, MSG, ME, NICK, QUIT, TOPIC, QUOTE.
- Rendering of mIRC formatting codes, timestamps and nick colours.
- Input history and nick completion.
- Ad-hoc `/server host [port]`.

## M2: Networks and identity

- The network list with servers, identity, login method, auto-join and connect commands.
- SASL PLAIN, SASL EXTERNAL with a client certificate, and NickServ fallback.
- Passwords in the OS keyring.
- Auto-reconnect with server rotation, rejoining channels afterwards.
- STS.
- Multiple simultaneous networks.
- Persistent settings on disk.

## M3: Daily driver (P1)

- Highlights and keywords, desktop notifications, buffer activity levels and the marker line.
- Logging to disk and scrollback restore.
- Buffer search and lastlog.
- Clickable URLs and the URL list.
- Ignore list, notify list, away handling.
- Channel operator actions, ban/exempt/invite/quiet list management, the channel list browser.
- Configurable keybindings.
- The form engine, with schema validation. The settings UI and network editor are built from TOML forms.
- Text event templates.
- The full IRCv3 P1 set: server-time, echo-message, chghost, setname, account-*, away-notify, multi-prefix, …

## M4: Customisation and extensibility

- User commands (aliases).
- Custom nick actions, buttons and startup commands.
- Per-channel option overrides.
- Proxy support.

## M4.5: Twitch profile

- The Twitch network profile: token login, twitch.tv caps, display names and colours, text badges,
  USERNOTICE/ROOMSTATE/CLEARCHAT/CLEARMSG handling, the Twitch rate-limit profile.
- Native Twitch emotes rendered inline, gated by the per-network remote media switch. This needs the
  inline-image rendering path in the message view.
- The Twitch setup wizard (form-based), starting with token pasting.
- After that (P2): OAuth device flow, Helix-backed moderation commands, image badges, third-party emotes.
- See [twitch](../protocol/twitch.md).

## M5: Extras (P2)

- DCC SEND/RECV/CHAT.
- Inline image previews with consent.
- Spell check, emoji picker.
- Typing indicators, replies.
- Newer IRCv3 drafts: chathistory, multiline, read-marker, …
- FiSH-style encryption as an extension.
- Importing a HexChat/ZoiteChat-format network list.

## Later (deferred, not scheduled)

- The plugin/scripting API and runtime (see [plugins](../extensibility/plugins.md)). The plugin-based bundled
  extensions (sysinfo, encryption) wait for it, or get built in if they are wanted sooner.
