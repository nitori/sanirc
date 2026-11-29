//! `state/session.toml`: the channels and queries open when sanirc quit, per
//! network, so the next start reopens them (with their history replayed).
//! Machine-managed: written on exit.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

fn version() -> u32 {
    VERSION
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default = "version")]
    pub version: u32,
    /// Keyed by network name (as in `networks.toml`).
    #[serde(default)]
    pub network: BTreeMap<String, NetworkSession>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkSession {
    /// Channels that were joined; rejoined on the next connection.
    pub channels: Vec<String>,
    /// Open queries, by nick.
    pub queries: Vec<String>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            version: VERSION,
            network: BTreeMap::new(),
        }
    }
}

impl Session {
    /// Read the file; a missing or broken one is an empty session (it's only
    /// a convenience).
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| crate::parse::<Self>(&text, path).ok())
            .map(|l| l.value)
            .unwrap_or_default()
    }

    pub fn to_toml(&self) -> String {
        let header = "# Channels and queries open when sanirc last quit; reopened on start. \
                      Written by sanirc on exit.\n";
        let body = toml::to_string(self).expect("plain data always serialises");
        format!("{header}{body}")
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::write_atomic(path, &self.to_toml())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_broken_file() {
        let mut s = Session::default();
        s.network.insert(
            "Libera".into(),
            NetworkSession {
                channels: vec!["#sanirc".into(), "#rust".into()],
                queries: vec!["bob".into()],
            },
        );
        let text = s.to_toml();
        let back: Session = crate::parse(&text, Path::new("s")).unwrap().value;
        assert_eq!(back, s);
        assert!(text.contains("[network.Libera]"), "{text}");

        let dir = std::env::temp_dir().join(format!("sanirc-session-{}", std::process::id()));
        let path = dir.join("state").join("session.toml");
        assert_eq!(Session::load(&path), Session::default());
        s.save(&path).unwrap();
        assert_eq!(Session::load(&path), s);
        std::fs::write(&path, "network = 5").unwrap();
        assert_eq!(Session::load(&path), Session::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
