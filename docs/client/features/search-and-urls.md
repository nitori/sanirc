# Search, Links and Media

## Buffer search

**P1.**

- Incremental find in the current buffer, with next and previous.
- Options: match case, regex, highlight all matches, and "follow" (re-run the search as new lines arrive).
- Keep the search position when the scrollback is trimmed (setting).
- Search across all buffers of a connection, or everywhere. **P2**
- Search in on-disk logs, with jump-to-context. **P2**

## Lastlog

**P1.** `/lastlog [-h] [-m] [-r] [--] <pattern>` prints matching lines from the current buffer's scrollback
into the buffer, or into a results view, as a compact result list.

| Flag | Meaning |
|---|---|
| `-h` | Also highlight the matches in place |
| `-m` | Match case |
| `-r` | The pattern is a regex |
| `--` | End of options |

## Link detection

**P1.** Detected spans in message bodies, topics and the user's own messages become clickable.

| Kind | Detection |
|---|---|
| URLs with a scheme | `http`, `https`, `ftp`, `irc`, `ircs`, `mailto`, `magnet`, `gopher`, `gemini`, … (configurable list) |
| Bare domains | `example.com/path`, validated against the public-suffix list to avoid false positives like `file.txt` |
| Email addresses | `user@example.com` → mailto |
| Channels | `#channel` (using the connection's `CHANTYPES`) → join or switch |
| Nicks | Known nicks in the current channel → context actions (P2) |
| IPv4 / IPv6 addresses | Optional |

Rules:
- Trailing punctuation (`.,;:!?)`) is excluded unless balanced, as with parentheses in Wikipedia URLs.
- Formatting codes inside a URL don't break it.
- Opening a URL can require a modifier key (setting), to avoid accidental opens.
- Context actions on a link: open, copy, and the user-defined [URL handlers](custom-actions.md#url-handlers).
- Hovering shows the full URL, which matters for IDN or homograph-looking domains. Showing punycode is P2.

## URL list

**P2.**

- A per-session list of recently seen URLs (configurable limit), with time, buffer and nick.
- Copy, open, clear, and save to a file.
- Optional logging of all URLs to a file.

## Inline media

**P2.** Off by default, opt-in.

### Per-network remote media switch

**P1**, since it gates Twitch emotes.

Every network has a **remote media** setting (`media.remote`, a checkbox in the network editor and in setup
wizards).

- **Default: off.** A network profile/preset may default it **on**, but only if **both** of these hold:
  1. The media comes from the service's **first-party** hosts, which already see the user's connection.
  2. The client **builds the URLs itself** from a fixed host template plus validated identifiers, e.g. an emote
     id restricted to `[A-Za-z0-9_]`. URLs are never taken from message content, so a message can't point the
     client at an arbitrary server.

  Example: the Twitch preset and Twitch's emote/badge CDN.
- Third parties never get a default-on: user-posted links, and extra emote services such as BTTV, FFZ or 7TV.

| `media.remote` | Network-provided media (emotes, badges; avatars from future metadata extensions) | Image links posted by users |
|---|---|---|
| **off** | Never fetched. Emotes and badges are shown as text. | Never fetched automatically. An explicit "preview" click on one link fetches that one URL, because the click is the consent. |
| **on** | Fetched automatically, but only from the provider's known hosts (e.g. Twitch's emote CDN) | Follow the global mode `media.inline_images` (click / auto for allowlisted domains) and the per-domain consent below |

Third-party providers, such as extra emote services, need their own opt-in on top of this.

### Link previews

- Clicking an image link (or an explicit "preview" action) fetches and shows the image below the message.
  Clicking again hides it.
- **No automatic fetching** by default. An option for automatic previews is per-domain or global, with a clear privacy warning.
- **Per-domain consent:** the first fetch from a domain asks the user. The answer can be remembered as an allowlist.
- Limits:
  - only image MIME types (verify the magic bytes, not just the header)
  - a maximum download size (e.g. 16 MiB)
  - a maximum number of redirects, re-checking consent on cross-domain redirects
  - a timeout, and decoded dimensions capped before rendering
- Respect the configured proxy.
- Animated GIF/WebP play on hover or click only.
- Link previews (page title or OpenGraph card) follow the same consent model. They are P2 and can come later.
