# Networks

The **network list** is the user's address book of IRC networks. Most users configure each network once and
then just connect.

## Network entry

| Field | Priority | Notes |
|---|---|---|
| Name | P0 | A unique display name. |
| Servers | P0 | Ordered. Each has a host, port, and TLS on/off (default on). |
| Identity | P1 | Nick, two alternative nicks, username and real name. Each can be "use global defaults" or overridden per network. |
| Login method and credentials | P1 | See [registration-and-auth](../protocol/registration-and-auth.md#login-methods). Credentials live in the keyring. |
| Client certificate | P1 | For SASL EXTERNAL or CertFP. Picked from the app-wide library (Settings → Certificates: generate, add a file, show and copy the fingerprint, rename, delete; see [connection](../protocol/connection.md#client-certificates)). **Done.** |
| Auto-join channels | P1 | A list of channels with optional keys. Kept in order. |
| Connect commands | P1 | Ordered commands run after registration. **Done** (the "On connect" tab, with the user modes and the auto-join list; see [registration](../protocol/registration-and-auth.md#post-registration)). |
| User modes on connect | P2 | E.g. `+iw` or `-x`, set at the end of the MOTD. **Done.** |
| Fallback encoding | P1 | See [connection](../protocol/connection.md#character-encoding). |
| Auto-connect on startup | P1 | |
| Favourite | P2 | Pin to the top of the list, or filter to favourites. |
| Use global proxy | P2 | |
| Accept invalid TLS certificate | P1 | With a warning. |
| Cycle servers until connected | P1 | |
| Prompt for password at connect | P2 | |
| Throttle outgoing messages | P1 | Default on. Turn off for a bouncer on localhost. |
| Remote media | P1 | Allow loading remote images (emotes, badges, previews) on this network. Off by default. A preset may default it on for first-party media (e.g. Twitch). See [inline media](search-and-urls.md#per-network-remote-media-switch). |
| Profile | P1 | `generic` or a special profile such as [`twitch`](../protocol/twitch.md). |
| Notes | P2 | Free text, e.g. links to the network's rules. |

The network editor is a [form](../configuration/forms.md). Setup wizards, e.g. for Twitch, create
network entries through the same form engine.

## Global defaults

- A global identity (nick, alternative nicks, username, real name) applies to every network that doesn't
  override it. **P0**
- Global quit and part reasons. Overriding them per network is P2. **P1**

## Preset networks

- Ship a curated preset list of well-known networks with TLS endpoints, e.g. Libera.Chat, OFTC, EFnet,
  IRCnet, QuakeNet, Rizon, Undernet, DALnet, hackint, Snoonet, Twitch. **P1**
- Presets are templates. Once the user edits one, it becomes theirs. Updating the presets must never
  overwrite user changes. **P1**
- Keep the list small and maintained rather than exhaustive.

## Connecting

| Feature | Priority |
|---|---|
| Connect a network from the list (new connection, or replace the current one if it is disconnected) | P0 |
| On startup, connect all auto-connect networks. If there are none, show the network list (setting). | P1 |
| `/server [-tls\|-insecure] [-noproxy] host [port] [password]`: ad-hoc connection in the current server context | P0 |
| `/newserver [-noconnect] host [port]`: ad-hoc connection in a new server context | P1 |
| `/servchan host port #channel`: connect and join | P2 |
| `/addserver <network> <host/port>`: create a network entry from the command line | P2 |
| `/server <network name>` connects a configured network by name | P1 |
| Open `irc://` and `ircs://` URLs, including from other apps when registered as the URL handler, mapping to a configured network when the host matches | P1 |
| Single-instance behaviour: a second launch with a URL forwards it to the running instance | P2 |
| Match an ad-hoc connection to a configured network via ISUPPORT `NETWORK` or the server hostname | P2 |

## Import

**P2.** Import a network list from other clients' config formats (HexChat `servlist.conf`, irssi).
The importer must only read user data files and must not depend on the other client being installed.

## Edge cases

- Two networks with the same server host are allowed. Names must be unique.
- Removing a network that is currently connected asks for confirmation and leaves the live connection alone
  until it disconnects.
- Server entries in other clients sometimes use a `host/+port` notation for TLS. The importer translates it.
  Our own format stores TLS as an explicit field.
