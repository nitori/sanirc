# Glossary

| Term | Meaning |
|------|---------|
| **Network** | A named group of IRC servers that share state (e.g. Libera.Chat). It is the unit the user configures in the network list. |
| **Server** | One host:port endpoint of a network. A network has one or more servers. The client tries them in order. |
| **Connection** | A live session to one server. Each connection has its own nick, channels and state. |
| **Buffer** | Anything that holds a scrollback of lines and usually an input target: the server buffer, a channel buffer, a query buffer, or a special buffer such as notices. The reference client calls these "sessions" or "tabs". |
| **Server buffer** | The per-connection buffer that shows MOTD, server notices, numerics not routed elsewhere, and connection status. |
| **Channel** | A named multi-user room. It starts with a channel type prefix, usually `#` or `&`, as advertised by `CHANTYPES`. |
| **Query** | A private one-to-one conversation with another nick. The reference client also calls it a "dialog". |
| **Nick** | A user's nickname on a network. |
| **Hostmask / prefix** | `nick!user@host`, identifying the source of a message. |
| **Mask** | A wildcard pattern over hostmasks (`*` and `?`), used for bans, ignores and so on. |
| **Account** | The services account a user is logged into. It is exposed by `account-notify`, `extended-join`, `account-tag` and WHOX. |
| **Mode** | A flag on a channel (`+m`, `+k key`, `+b mask`) or on a user (`+i`, `+w`). |
| **Prefix / status** | A channel privilege such as op `@`, halfop `%` or voice `+`, as advertised by `PREFIX`. |
| **ISUPPORT** | The `005` numeric where the server advertises its features and limits. |
| **CAP** | IRCv3 capability negotiation. Client and server agree on optional protocol extensions. |
| **Message tags** | IRCv3 key/value metadata attached to a message, such as `time`, `msgid` or `account`. Tags starting with `+` are client-only tags. |
| **Casemapping** | The rule that decides which nicks and channel names count as equal, e.g. `rfc1459`, where `[]\~` are the lowercase forms of `{}|^`. |
| **SASL** | An authentication framework used during registration (PLAIN, EXTERNAL, SCRAM-SHA-*). |
| **STS** | Strict Transport Security. A server policy that tells clients to always use TLS. |
| **CTCP** | Client-To-Client Protocol. Messages wrapped in `\x01` inside PRIVMSG/NOTICE, e.g. ACTION or VERSION. |
| **DCC** | Direct Client-to-Client. Peer-to-peer TCP connections for file transfer and chat, negotiated via CTCP. |
| **Highlight / mention** | A message that matches the user's nick or a configured keyword. It gets stronger alerting. |
| **Text event** | A named, templated kind of output line, such as "Channel Message" or "Join". Users can customise how each one looks. |
| **Marker line** | A visual divider in a buffer that marks where the user stopped reading. |
| **Scrollback** | The in-memory history of lines held by a buffer. |
| **Lag** | The measured round-trip time between client and server. |
| **Notify list** | The list of nicks whose online/offline status the user wants to track (the "friends list"). |
| **Bouncer (BNC)** | A proxy that stays connected to IRC for the user and replays missed messages, e.g. ZNC or soju. |
| **Chanop** | Channel operator. |
