# Bundled Extensions

The reference client ships several add-ons alongside the core. Here is what we keep, change or drop.
Wherever possible, these should be written against the [plugin API](plugins.md) so they double as
reference plugins.

| Extension | What it does | Our plan | Pri |
|---|---|---|---|
| **Message encryption (FiSH-compatible)** | Encrypts messages per channel or nick with a shared key (Blowfish, ECB/CBC). Keys can be exchanged with DH1080. Commands set, delete and exchange keys, and show which buffers are encrypted. | Optional extension, off by default. Interop only. Document that it is weak by modern standards. | P2 |
| **Exec** | Run a shell command. Print its output or send it to the target. Signal and write to the process. | Built-in `/exec` family, disabled by default (see [commands](../features/commands.md#external-processes-unix-like-p2)). Use argument splitting without a shell where possible. | P2 |
| **System info** | `/sysinfo` prints OS, CPU, memory, GPU, uptime etc. to the buffer, or announces it. | A simple plugin. Fields are configurable. | P2 |
| **DCC checksum** | Computes SHA-256 of sent and received DCC files and prints it. | Built into the DCC transfer list (see [dcc](../protocol/dcc.md#transfer-behaviour)). | P2 |
| **Scripting language hosts** (Python, Perl, Lua) | Run scripts written in those languages against the client API. | Replaced by our own plugin runtime (see [plugins](plugins.md)). No HexChat script compatibility. | — |
| **Update checker** (Windows) | Checks for new versions. | Leave to OS package managers. An opt-in "check for updates" may come later. | — |
| **D-Bus remote control** | Lets external programs drive the client. | Dropped. Single-instance URL forwarding covers the main use (see [networks](../features/networks.md#connecting)). | — |
| **Built-in ident server** | Answers ident queries. | Built in (see [connection](../protocol/connection.md#ident-server)). | P2 |
| **Tray / notification integration** | Tray icon, blinking, balloons. | Part of the core alert system (see [highlights](../features/highlights-and-alerts.md)). | P1/P2 |
