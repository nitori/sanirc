# Plugins and Scripting

> **Status: deferred.** Plugins are listed so the feature baseline is complete, but they are **not part of
> the initial scope**. No plugin runtime will be built in the early milestones. The only ask for now is to
> avoid designs that would rule plugins out later: keep the text events and commands as a central
> dispatch point.

**P2** overall.

## Goals

- Let users add commands, react to IRC traffic, change or suppress output, and automate tasks.
- A bad plugin must not crash or freeze the client. Isolate faults, and impose time limits where the runtime allows.
- A stable, versioned API.

## Runtime

This is an open decision. The candidates:

| Option | Pros | Cons |
|---|---|---|
| **Lua** (embedded, e.g. via `mlua`) | Tiny, fast, familiar to IRC scripters, easy hot reload | Dynamic typing. Sandboxing needs care. |
| **WebAssembly components** (e.g. `wasmtime`) | Real sandbox, any source language, capability-based permissions | Heavier. Tooling for plugin authors is less friendly. |
| **Rhai** | Pure Rust, simple to embed | Small ecosystem |
| **Native dynamic libraries** | Full power | No sandbox. Unstable Rust ABI. Crashes take down the client. **Not recommended.** |

**Recommendation:** start with **Lua** for user scripts. It gives the fastest path to usefulness. Keep the
API surface runtime-agnostic, so that a WASM host can be added later for sandboxed or third-party plugins.

## Lifecycle

- Plugins are loaded from the `plugins/` directory at startup (setting) and with `/load`. **P2**
- `/unload`, `/reload`, `/plugins` (list). **P2**
- Each plugin declares metadata: name, version, description, author and API version. **P2**
- Unloading releases all hooks, timers, buffers and UI entries the plugin registered. **P2**
- Errors in a plugin are reported in a plugin log or buffer and never propagate. **P2**

## API surface

This is the capability list from the baseline, expressed in our terms.

### Hooks

| Hook | Description |
|---|---|
| **Command** | Register `/name`, with help text and a priority. It receives words and word-to-end-of-line. It can consume the command or let it pass on. |
| **Server message** | Called for each incoming IRC message by command or numeric (`PRIVMSG`, `JOIN`, `001`, `*` for all). It gets the parsed message including **tags** and the server time. It can consume or pass. |
| **Text event** | Called before a [text event](../features/text-events.md) is printed, with the event name and arguments. It can let it pass, modify the arguments and re-emit, or suppress. |
| **Outgoing** | Called before a line is sent. It can modify or drop it. (P2) |
| **Timer** | Run a callback after a delay, once or repeating. |
| **Socket / async** | Watch a socket or file descriptor, or run async tasks (e.g. HTTP) without blocking the UI. Depends on the runtime. |
| **Lifecycle** | Connect, disconnect, buffer opened/closed/focused, app start/quit. |

Every hook has a **priority** (highest to lowest). When it returns, the callback chooses how far the event
propagates:

| Return | Effect |
|---|---|
| none | Continue normally |
| stop plugins | Later plugins don't see it, but the client still handles it |
| stop client | Other plugins see it, but the client doesn't handle it |
| stop all | Consume completely |

### Context

- Every call runs with a **current context**: a connection plus a buffer.
- Find a context by network and/or channel name, get the current one, or switch to another for subsequent calls.
- Hooks are invoked with the context of the event.

### Actions

| Function | Description |
|---|---|
| print | Print text (with formatting codes) to the context's buffer |
| command | Run a command as if typed, through full resolution |
| emit_event | Emit a text event with arguments, optionally with a timestamp. It goes through the hooks. |
| send_raw | Queue a raw line (subject to throttling and CR/LF sanitising) |
| send_modes | Mass-mode helper that batches per `MODES` |
| strip | Strip formatting codes from a string |
| nick_compare | Compare nicks using the connection's casemapping |

### Info queries

Own nick, network, server, channel, topic, away reason, connection state, lag, negotiated caps, ISUPPORT
values, client version, config dir, current input text, encoding, window/app focus state.

### Lists

Iterate structured data: **buffers** (type, name, network, activity, flags), **users** in a channel (nick,
host, account, prefixes, away, real name, last-spoke time), **notify list**, **ignore list**, **DCC
transfers**, and the **channel list** browser results.

### Settings

- Read global settings by key.
- Per-plugin persistent preferences: get, set, delete and list string or integer values. Stored under the
  plugin's namespace.

### UI integration

- Add or remove entries in the user menu, nick actions and buffer actions. **P2**
- Ask the user for input: a string, an integer, yes/no, or a file/folder picker. The answer comes back through a callback. **P2**
- Ship settings pages and wizards as [forms](../configuration/forms.md): the plugin declares the contract,
  bound only to its own `plugin.<name>.*` keys, and ships a TOML layout. Both are validated the same way as
  built-in forms. **P2**
- Show a desktop notification. **P2**
- Set the input line text and cursor. **P2**
- Create plugin-owned buffers and handle their input. **P2**
- Register bindable keyboard actions. **P2**

### Permissions

**P2**, WASM host only. Capabilities are granted per plugin: network access, filesystem, exec, raw send.
Lua scripts are treated as trusted local code.
