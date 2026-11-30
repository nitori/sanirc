# Vision

## What sanirc is

A fast, native, keyboard-friendly IRC client for Linux, macOS and Windows. It treats modern IRC
(IRCv3, SASL, TLS) as the normal case and still behaves well on old or unusual servers.

## Goals

1. **Modern by default.** Use TLS on port 6697 unless told otherwise. Negotiate IRCv3 capabilities. Prefer SASL
   over NickServ messages. Honour STS policies.
2. **Feature-complete for real use.** Someone used to a classic graphical IRC client should not miss anything
   important: multiple networks, highlights, logging, ignore lists, notify lists, channel operator tools,
   user aliases, keybindings, scripting.
3. **Fast with large scrollback.** Thousands of lines across dozens of buffers must render and scroll
   smoothly. That is a big reason for choosing GPUI.
4. **Keyboard first, mouse friendly.** Every common action has a shortcut, and every shortcut can be rebound.
5. **Secure and private by default.**
   - Passwords live in the OS keyring.
   - Certificates are validated.
   - Remote media from third parties is never fetched without consent. The switch is per network.
     First-party media of the service you connected to, such as Twitch's emote CDN, may be on by default:
     that service already sees your connection, and the client builds those URLs itself instead of taking
     them from messages. It stays visible and can be switched off.
   - The CTCP VERSION reply can be minimised.
6. **Extensible.** A plugin/scripting API lets users add behaviour without forking.
7. **Predictable configuration.** Settings are human-readable, layered (global → network → channel), and
   take effect without a restart wherever that is feasible.

## Non-goals

- **Being a bouncer.** sanirc connects directly. It works well behind a bouncer (ZNC, soju) through
  server-time and playback support, but it does not keep connections alive while closed.
- **Pixel-for-pixel resemblance** to any existing client.
- **Compatibility with HexChat plugins or scripts.** Our plugin API is our own. Importing *user data*
  such as the network list, ignore list and notify list may be offered (P2).
- **Legacy transports and platform glue.** Wingate proxies, D-Bus remote control, and Windows-only update
  checkers are out.
- **A terminal UI.** GPUI is the only front-end we target for now.

## Guiding principles

- **Protocol correctness over guesswork.** Parse ISUPPORT and CAP values and follow them. Don't hard-code
  per-network quirks unless they are unavoidable, and if they are, isolate them behind a network profile
  (e.g. [Twitch](../protocol/twitch.md)).
- **Bytes on the wire, text at the edges.** IRC has no defined encoding. The protocol layer works on
  octets, and decoding is a per-connection policy (see [connection](../protocol/connection.md#wire-format-bytes-not-text)).
- **The protocol engine is testable without the UI.** Feed it raw lines and assert on the events and state
  that come out.
- **Nothing is silently dropped.** Ignored, filtered or hidden content should be explainable: why didn't
  I see this message?
- **Safe defaults, explicit opt-outs.** Insecure options exist, such as accepting an invalid certificate or
  using plaintext, but they are per-network and come with clear warnings.
- **Sensible out of the box.** A new user should be able to pick a network from a preset list and chat
  within a minute.
