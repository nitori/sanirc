//! `channels.toml`: options of single channels that differ from the network's
//! and the global settings (`docs/client/configuration/storage.md#channel-options`).
//!
//! ```toml
//! [[channel]]
//! network = "libera"
//! channel = "#rust"
//! joinpart = "hide"
//! ```

use serde::Deserialize;

use crate::settings::JoinPartMode;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ChannelsFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default, rename = "channel")]
    pub entries: Vec<ChannelEntry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ChannelEntry {
    /// The network's name in `networks.toml`.
    pub network: String,
    pub channel: String,
    /// Overrides `display.joinpart` (and the network's `joinpart`).
    pub joinpart: Option<JoinPartMode>,
}

impl ChannelsFile {
    /// The entry of a channel on `network` (compared without regard to ASCII
    /// case) whose name `is_channel` accepts. The caller compares channel
    /// names with the connection's casemapping.
    pub fn find(&self, network: &str, is_channel: impl Fn(&str) -> bool) -> Option<&ChannelEntry> {
        self.entries
            .iter()
            .find(|e| e.network.eq_ignore_ascii_case(network) && is_channel(&e.channel))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn entries_are_found_by_network_and_channel() {
        let text = "[[channel]]\nnetwork = \"Libera\"\nchannel = \"#Rust\"\njoinpart = \"hide\"\n\n\
                    [[channel]]\nnetwork = \"oftc\"\nchannel = \"#rust\"\n";
        let file: ChannelsFile = crate::parse(text, Path::new("c")).unwrap().value;
        let lower = |name: &'static str| move |c: &str| c.to_ascii_lowercase() == name;
        let e = file.find("libera", lower("#rust")).unwrap();
        assert_eq!(e.joinpart, Some(JoinPartMode::Hide));
        assert_eq!(file.find("OFTC", lower("#rust")).unwrap().joinpart, None);
        assert!(file.find("libera", lower("#other")).is_none());
        assert!(file.find("efnet", lower("#rust")).is_none());

        let empty: ChannelsFile = crate::parse("", Path::new("c")).unwrap().value;
        assert!(empty.entries.is_empty());
    }
}
