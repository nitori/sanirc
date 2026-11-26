//! The commented `networks.toml` written on first start.

/// The starter file, with the user's default nick filled in.
pub fn networks_template(nick: &str) -> String {
    let nick = toml::Value::String(nick.to_string()).to_string();
    TEMPLATE.replace("{nick}", &nick)
}

const TEMPLATE: &str = r##"# sanirc network list.
#
# Edit this file, then run /reload in sanirc. Connect with /connect <name>.
# Passwords do not belong here: put them in secrets.toml next to this file:
#
#   [network."Libera.Chat"]
#   sasl_password = "…"
#   server_password = "…"     # PASS, e.g. for a bouncer
#
version = 1

# Defaults for every network that does not set its own.
[identity]
nick = {nick}
# alt_nicks = ["nick_", "nick__"]
# username = "nick"
# realname = "Your Name"

# Each [[network]] entry supports:
#   name                 unique display name; used by /connect
#   servers              tried in order: [{ host = "…", port = 6697, tls = true }]
#                        (port defaults to 6697 with TLS, 6667 without; TLS is on by default)
#   autoconnect          connect on startup (default false)
#   nick, alt_nicks, username, realname    override [identity]
#   login                "none" (default), "server-password" or "sasl-plain"
#   sasl_username        SASL account, defaults to the nick
#   sasl_required        disconnect if SASL fails (default false: continue with a warning)
#   autojoin             ["#chan", { channel = "#secret", key = "…" }]
#   reconnect            reconnect after an unexpected disconnect (default true)
#   throttle             pace outgoing messages (default true; turn off for a local bouncer)
#   accept_invalid_cert  skip TLS certificate checks (default false; test servers only)
#   encoding             fallback for non-UTF-8 text (default "windows-1252")

[[network]]
name = "Libera.Chat"
servers = [{ host = "irc.libera.chat" }]
# autoconnect = true
# login = "sasl-plain"
# autojoin = ["#libera"]

[[network]]
name = "OFTC"
servers = [{ host = "irc.oftc.net" }]
"##;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{NetworksFile, parse};

    #[test]
    fn template_is_valid() {
        let text = networks_template("ali\"ce");
        let l = parse::<NetworksFile>(&text, Path::new("networks.toml")).unwrap();
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        assert!(l.value.validate().is_empty());
        assert_eq!(l.value.identity.nick.as_deref(), Some("ali\"ce"));
        assert_eq!(l.value.networks.len(), 2);
    }
}
