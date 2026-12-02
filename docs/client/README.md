# sanirc — Design Documents

sanirc is a desktop IRC client written in Rust, using [GPUI](https://gpui.rs/) for its user interface.

This folder holds the **feature baseline**: what the client must do, described independently of how the
UI looks and how the code is laid out. UI/visual design and code architecture will get their own documents
later.

## Clean-room note

The feature set was surveyed from a mature, long-lived open-source IRC client family (X-Chat → HexChat)
to make sure we don't forget anything users rely on. These documents describe **behaviour and
requirements in our own words**. They contain no code and no copied text from that project.

When implementing, work from these documents and from the public IRC specifications
([modern.ircdocs.horse](https://modern.ircdocs.horse/), [ircv3.net](https://ircv3.net/specs/)),
**not** from the reference client's source code.

## Priority legend

Every feature carries a priority tag:

| Tag    | Meaning                                                                  |
|--------|--------------------------------------------------------------------------|
| **P0** | Minimum viable client. Needed before anyone can chat with it.            |
| **P1** | Needed before it can be someone's daily driver.                          |
| **P2** | Nice to have. Planned, but not blocking.                                 |
| **—**  | Deliberately not planned (legacy, platform-specific, or superseded).     |

Requirement language follows RFC 2119 loosely: **must**, **should**, **may**.

## Map

### Overview
- [overview/vision.md](overview/vision.md): goals, non-goals, guiding principles
- [overview/glossary.md](overview/glossary.md): IRC and sanirc terminology
- [overview/roadmap.md](overview/roadmap.md): milestones that group features into deliverable steps

### Protocol
- [protocol/connection.md](protocol/connection.md): transport, TLS, STS, proxies, reconnect, lag, throttling, encoding
- [protocol/registration-and-auth.md](protocol/registration-and-auth.md): connection registration, nick fallback, SASL and other login methods
- [protocol/ircv3.md](protocol/ircv3.md): capability negotiation and the IRCv3 extensions we support
- [protocol/isupport-and-modes.md](protocol/isupport-and-modes.md): server feature advertisement, casemapping, modes, numerics
- [protocol/ctcp.md](protocol/ctcp.md): client-to-client protocol (ACTION, VERSION, PING, …)
- [protocol/dcc.md](protocol/dcc.md): direct client connections (file transfer and chat)
- [protocol/twitch.md](protocol/twitch.md): Twitch chat profile (twitch.tv caps, emotes, badges, moderation events, room state)

### Features
- [features/networks.md](features/networks.md): the network list, servers, identities, auto-join, connect commands
- [features/buffers.md](features/buffers.md): server, channel and query buffers, activity, message routing
- [features/message-display.md](features/message-display.md): rendering chat lines, formatting codes, colours, timestamps, noise filtering
- [features/text-events.md](features/text-events.md): the event catalogue and user-customisable output templates
- [features/channels.md](features/channels.md): topic, modes, user list, operator actions, ban lists, channel browser
- [features/input.md](features/input.md): the input line, history, completion, spell check, paste handling
- [features/commands.md](features/commands.md): built-in slash commands and user-defined aliases
- [features/highlights-and-alerts.md](features/highlights-and-alerts.md): mentions, keywords, desktop notifications, sounds
- [features/presence.md](features/presence.md): away status and the friends/notify list
- [features/ignore-and-flood.md](features/ignore-and-flood.md): ignore rules and flood protection
- [features/search-and-urls.md](features/search-and-urls.md): buffer search, lastlog, link detection, URL list, inline images
- [features/logging.md](features/logging.md): chat logs, scrollback restore, raw protocol log
- [features/keybindings.md](features/keybindings.md): configurable keyboard shortcuts and their actions
- [features/custom-actions.md](features/custom-actions.md): user-defined nick actions, buttons, menus, startup commands
- [features/dialogs.md](features/dialogs.md): modal dialogs for confirmations, passwords and errors

### Configuration
- [configuration/settings.md](configuration/settings.md): settings model, scopes, and the settings catalogue
- [configuration/storage.md](configuration/storage.md): where and how configuration, secrets and logs are stored
- [configuration/forms.md](configuration/forms.md): declarative TOML forms and wizards, schema validation, OAuth via the system browser

### UI
- [ui/components.md](ui/components.md): the shared components (buttons, fields, fieldsets, banners, …), spacing and text sizes

### Extensibility
- [extensibility/plugins.md](extensibility/plugins.md): plugin/scripting API surface
- [extensibility/bundled-extensions.md](extensibility/bundled-extensions.md): optional extras (encryption, exec, sysinfo, …)

### Decisions
Architecture decision records (ADRs) for choices that shape the requirements above.
- [decisions/0001-sans-io-protocol-core.md](decisions/0001-sans-io-protocol-core.md): the protocol core is a sans-IO state machine with a role-neutral message layer
