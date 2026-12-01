# Commands

## Resolution order

When the user enters `/name args`, the client resolves it in this order: **P0**

1. **Plugin commands.** A plugin may consume the command or let it pass.
2. **User commands** (aliases, see below).
3. **Built-in client commands.**
4. **Server passthrough.** Anything unknown is sent to the server as `NAME args`, so that services aliases and
   ircd-specific commands (`/whois`, `/who`, `/oper`, `/stats`, `/cs`, `/ns`, …) work without the client knowing them.

Command names are case-insensitive. A unique prefix does **not** auto-expand: explicit aliases are safer.

## Help

- `/help` lists the commands. `/help <command>` shows usage and a description. **P0**
- Help covers built-ins, user commands (showing their expansion) and plugin commands (with plugin-supplied help). **P1**

## Built-in commands

Usage syntax: `<required>`, `[optional]`, `a|b` alternatives.

### Connection
| Command | Description | Pri |
|---|---|---|
| `/server [-tls\|-insecure] [-noproxy] <host\|network> [port] [password]` | Connect in the current server context | P0 |
| `/newserver [-noconnect] <host> [port]` | Connect in a new server context | P1 |
| `/servchan <host> <port> <#channel>` | Connect and join | P2 |
| `/reconnect [all]` | Reconnect the current connection, or every connection | P0 |
| `/disconnect` (alias `/discon`) | Disconnect without quitting the app | P0 |
| `/quit [reason]` | Send QUIT on the current connection | P0 |
| `/exit` | Quit the application. Sends QUIT to all connections. | P1 |
| `/quote <raw line>` (alias `/raw`) | Send a raw line to the server | P0 |
| `/lagcheck` | Force a lag measurement | P2 |
| `/flushq` | Discard the pending send queue | P1 |
| `/charset [encoding]` | Show or set the connection encoding | P2 |
| `/cap` | Show negotiated capabilities and ISUPPORT for the connection | P1 |

### Channels
| Command | Description | Pri |
|---|---|---|
| `/join <#chans> [keys]` (alias `/j`) | Join channels | P0 |
| `/part [#chan] [reason]` (alias `/leave`) | Leave a channel | P0 |
| `/cycle [#chan]` | Part and rejoin | P1 |
| `/topic [text]` | Show or set the topic | P0 |
| `/names [#chan]` | List users | P1 |
| `/list [filters]` | Open the channel browser | P1 |
| `/invite <nick> [#chan]` | Invite | P1 |
| `/mode [target] <modes> [params]` | Change modes | P0 |
| `/banlist [#chan]` | Open the list-mode editor | P1 |

Operator commands are listed in [channels](channels.md#operator-actions).

### Messaging
| Command | Description | Pri |
|---|---|---|
| `/msg <target> <text>` | Send a message without opening a query. Target `.` means the last nick messaged. A `=nick` target means DCC chat. | P0 |
| `/query [-nofocus] <nick> [text]` | Open a query buffer, optionally sending text | P0 |
| `/me <action>` | Action (CTCP ACTION) | P0 |
| `/notice <target> <text>` | Send a notice | P0 |
| `/say <text>` | Send text literally, even if it starts with `/` | P1 |
| `/ctcp <target> <cmd> [args]` | Send a CTCP; done | P1 |
| `/nctcp <target> <cmd> [args]` | Send a CTCP reply; done | P2 |
| `/ping <target>` | CTCP PING with round-trip time; done | P1 |
| `/reply <msgid> <text>` | Threaded reply | P2 |
| `/typing [active\|paused\|done] [target]` | Manually send a typing notification | P2 |
| `/wallchops <text>` | Message the channel operators | P2 |

### Identity and presence
| Command | Description | Pri |
|---|---|---|
| `/nick <nick>` | Change nick | P0 |
| `/oper [name password]` | Log in as an IRC operator; without arguments, with the login saved for the network (done) | P1 |
| `/away [reason]` | Set away | P1 |
| `/back` | Clear away | P1 |
| `/notify [-n net1,net2] [nick]` | Show the notify list, or add/remove a nick (toggle); done | P1 |
| `/ignore <mask> [types…] [options]` | Add or update an ignore (see [ignore](ignore-and-flood.md)) | P1 |
| `/unignore <mask> [quiet]` | Remove an ignore | P1 |
| `/ghost <nick> [password]` | Reclaim a nick through services | P2 |
| `/id <password>` | Identify to NickServ | P2 |
| `/setname <real name>` | Change real name (needs `setname`); done | P2 |

### Information
| Command | Description | Pri |
|---|---|---|
| `/whois <nick>` | Passthrough, but with formatted output (see numerics) | P0 |
| `/dns <nick\|host\|ip>` | Resolve a host locally, using the nick's host if a nick is given | P2 |
| `/country <code\|pattern>` | Look up a country by TLD code | — |

### Buffers and display
| Command | Description | Pri |
|---|---|---|
| `/clear [all\|history\|-N]` | Clear the scrollback or input history | P1 |
| `/close [-queries]` | Close the current buffer, or all queries | P1 |
| `/echo <text>` | Print locally | P1 |
| `/lastlog [-h] [-m] [-r] [--] <pattern>` | Search the buffer. `-h` highlights matches in place, `-m` matches case, `-r` uses a regex. | P1 |
| `/settab <name>` | Rename the buffer locally | P2 |
| `/url <url>` | Open a URL in the browser | P2 |
| `/window <n\|name\|next\|prev>` | Switch buffer | P1 |

### Multi-target
| Command | Description | Pri |
|---|---|---|
| `/allchan <command>` | Run in every joined channel on every connection | P2 |
| `/allchanl <command>` | Run in every channel on the current connection | P2 |
| `/allserv <command>` | Run in every connection's server context | P2 |
| `/doat <#chan,list[/network]> <command>` | Run in specific buffers | P2 |

### Configuration
| Command | Description | Pri |
|---|---|---|
| `/set [-quiet] [key [value]]` | Show or set a setting. A key with wildcards lists matches. `-on`/`-off`/`-toggle` for booleans. | P1 |
| `/unset <key>` | Reset to the default | P1 |
| `/chanopt [-quiet] [key [value]]` | Show or set per-channel options | P1 |
| `/alias <name> [expansion]` | Create, show or delete a user command from the command line | P2 |

### Plugins and scripting
| Command | Description | Pri |
|---|---|---|
| `/load <file>`, `/unload <name>`, `/reload <name>` | Manage plugins | P2 |
| `/plugins` | List loaded plugins | P2 |
| `/settext <text>`, `/setcursor [+\|-]<pos>` | Control the input line (useful from keybindings and scripts) | P2 |

### Debugging
| Command | Description | Pri |
|---|---|---|
| `/rawlog` | Open the raw protocol log for the connection | P1 |
| `/caps` | Show the IRCv3 capabilities enabled on the connection (with their values) and those offered but not enabled. Also "Capabilities" in the Server menu and the server buffer's context menu. | P1 |
| `/recv <raw line>` | Inject a line as if the server sent it (for testing) | P2 |

### External processes (Unix-like, P2)
| Command | Description |
|---|---|
| `/exec [-o] <command>` | Run a shell command. Its output is printed locally, or sent to the target with `-o`. |
| `/execkill [-9]`, `/execstop`, `/execcont` | Signal the running process |
| `/execwrite [-q] <text>` | Write to the process's stdin |

Exec is disabled by default and needs an explicit opt-in setting.

### DCC
See [dcc](../protocol/dcc.md#commands).

### Not planned (—)

- Wingate/telnet gateway connections.
- Commands that drive specific widgets of the reference UI: tray blinking, legacy button/menu editing,
  modal input prompts, user list selection. Equivalents live in the plugin API or in
  [custom actions](custom-actions.md).
- Immediate kill-without-quit.

## User commands

**P1.** User commands are aliases defined in settings and can be edited in a UI and via `/alias`.

- A name maps to one or more command lines. Defining the same name twice runs both definitions in order.
- Expansion runs each resulting line through command resolution. Recursion is detected and stopped.
- Substitution codes:

| Code | Expands to |
|---|---|
| `%1` … `%9` | Word *n* of the arguments |
| `&1` … `&9` | Word *n* to the end of the line |
| `%*` | All arguments |
| `%c` | Current channel / target |
| `%e` | Current network name |
| `%n` | Own nick |
| `%t` | Current date/time |
| `%v` | Client version |
| `%%` | Literal `%` |

- If a referenced argument is missing, the command fails with usage help instead of sending something partial.

### Default user commands

Shipped as editable defaults:

| Alias | Expansion |
|---|---|
| `/j` | `/join &1` |
| `/leave` | `/part &1` |
| `/raw` | `/quote &1` |
| `/ns`, `/cs`, `/hs`, `/ms`, `/os`, `/bs` | `/msg NickServ &1`, `/msg ChanServ &1`, … |
| `/wii` | `/quote WHOIS %1 %1` (WHOIS including idle time) |
| `/banlist` | open the ban list editor |
| `/umode` | `/mode %n &1` |
