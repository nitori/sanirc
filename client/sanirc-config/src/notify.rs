//! `notify.toml`: the notify list, nicks whose coming and going is reported
//! (`docs/client/features/presence.md#notify-list`).
//!
//! ```toml
//! [[notify]]
//! nick = "bob"
//!
//! [[notify]]
//! nick = "carol"
//! networks = ["libera"]   # only there; without it, on every network
//! ```

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct NotifyFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default, rename = "notify")]
    pub entries: Vec<NotifyEntry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct NotifyEntry {
    pub nick: String,
    /// The networks it is watched on (by name); empty: all of them.
    #[serde(default)]
    pub networks: Vec<String>,
}

impl NotifyEntry {
    /// Whether it is watched on `network` (`None`: a connection without a
    /// name in `networks.toml`, which only gets entries for all networks).
    pub fn applies_to(&self, network: Option<&str>) -> bool {
        self.networks.is_empty()
            || network.is_some_and(|n| self.networks.iter().any(|x| x.eq_ignore_ascii_case(n)))
    }
}

impl NotifyFile {
    /// The nicks watched on `network`.
    pub fn nicks_for(&self, network: Option<&str>) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.applies_to(network))
            .map(|e| e.nick.clone())
            .collect()
    }

    /// The entry for `nick` (compared without regard to ASCII case).
    pub fn find(&self, nick: &str) -> Option<&NotifyEntry> {
        self.entries
            .iter()
            .find(|e| e.nick.eq_ignore_ascii_case(nick))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_apply_to_their_networks() {
        let file: NotifyFile = toml::from_str(
            "[[notify]]\nnick = \"bob\"\n[[notify]]\nnick = \"carol\"\nnetworks = [\"Libera\"]\n",
        )
        .unwrap();
        assert_eq!(file.nicks_for(Some("libera")), ["bob", "carol"]);
        assert_eq!(file.nicks_for(Some("other")), ["bob"]);
        assert_eq!(file.nicks_for(None), ["bob"]);
        assert!(file.find("BOB").is_some());
    }
}
