//! `state/sts.toml`: STS policies learned from servers
//! (`docs/client/protocol/connection.md#strict-transport-security-sts`). Machine-managed:
//! the client writes it whenever a policy changes.
//!
//! Time is passed in as Unix seconds, so this stays testable.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

/// All known policies, keyed by hostname (lowercase, without a trailing dot).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StsPolicies {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    policy: BTreeMap<String, StsPolicy>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StsPolicy {
    /// The secure port the policy was received on; plaintext connections to
    /// the host go here instead.
    pub port: u16,
    /// Seconds, as last advertised; used to reschedule the expiry on disconnect.
    pub duration: u64,
    /// Unix time after which the policy no longer applies.
    pub expires: u64,
}

fn version() -> u32 {
    VERSION
}

impl Default for StsPolicies {
    fn default() -> Self {
        Self {
            version: VERSION,
            policy: BTreeMap::new(),
        }
    }
}

fn key(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

impl StsPolicies {
    /// The policy for `host`, unless it has expired.
    pub fn get(&self, host: &str, now: u64) -> Option<&StsPolicy> {
        self.policy.get(&key(host)).filter(|p| p.expires > now)
    }

    /// Store (or refresh) the policy advertised on a secure connection to
    /// `host:port`. A zero duration removes it. Returns whether anything changed.
    pub fn set(&mut self, host: &str, port: u16, duration: u64, now: u64) -> bool {
        if duration == 0 {
            return self.policy.remove(&key(host)).is_some();
        }
        let new = StsPolicy {
            port,
            duration,
            expires: now.saturating_add(duration),
        };
        self.policy.insert(key(host), new) != Some(new)
    }

    /// Restart the expiry of `host`'s policy from `now` (the connection closed).
    pub fn reschedule(&mut self, host: &str, now: u64) -> bool {
        match self.policy.get_mut(&key(host)) {
            Some(p) => {
                let expires = now.saturating_add(p.duration);
                let changed = p.expires != expires;
                p.expires = expires;
                changed
            }
            None => false,
        }
    }

    /// Drop expired policies.
    pub fn prune(&mut self, now: u64) {
        self.policy.retain(|_, p| p.expires > now);
    }

    pub fn is_empty(&self) -> bool {
        self.policy.is_empty()
    }

    pub fn to_toml(&self) -> String {
        let header = "# STS policies learned from servers. Written by sanirc; deleting a policy \
                      allows plaintext connections to that host again.\n";
        let body = toml::to_string(self).expect("plain data always serialises");
        format!("{header}{body}")
    }

    /// Write the file atomically, without expired policies.
    pub fn save(&mut self, path: &Path, now: u64) -> std::io::Result<()> {
        self.prune(now);
        crate::write_atomic(path, &self.to_toml())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_expire() {
        let mut s = StsPolicies::default();
        assert!(s.set("IRC.Example.org.", 6697, 100, 1000));
        let p = *s.get("irc.example.org", 1000).unwrap();
        assert_eq!(
            p,
            StsPolicy {
                port: 6697,
                duration: 100,
                expires: 1100
            }
        );
        assert!(s.get("irc.example.org", 1099).is_some());
        assert!(s.get("irc.example.org", 1100).is_none());
        assert!(s.get("other.example.org", 1000).is_none());
    }

    #[test]
    fn refresh_and_remove() {
        let mut s = StsPolicies::default();
        s.set("h", 6697, 100, 1000);
        assert!(
            !s.set("h", 6697, 100, 1000),
            "same advertisement, same moment"
        );
        assert!(s.set("h", 6697, 100, 1050));
        assert_eq!(s.get("h", 1050).unwrap().expires, 1150);
        assert!(s.set("h", 6697, 0, 1060));
        assert!(s.is_empty());
        assert!(!s.set("h", 6697, 0, 1060));
    }

    #[test]
    fn reschedule_uses_last_duration() {
        let mut s = StsPolicies::default();
        assert!(!s.reschedule("h", 5));
        s.set("h", 6697, 100, 1000);
        assert!(s.reschedule("H", 2000));
        assert_eq!(s.get("h", 2000).unwrap().expires, 2100);
    }

    #[test]
    fn toml_round_trip_and_prune() {
        let mut s = StsPolicies::default();
        s.set("a.example", 6697, 100, 1000);
        s.set("b.example", 7000, 10, 1000);
        let text = s.to_toml();
        let back: StsPolicies = crate::parse(&text, Path::new("sts.toml")).unwrap().value;
        assert_eq!(back, s);
        assert!(text.contains("version = 1"), "{text}");

        s.prune(1050);
        assert!(s.get("a.example", 1050).is_some());
        assert!(!s.policy.contains_key("b.example"));
    }

    #[test]
    fn save_writes_atomically() {
        let dir = std::env::temp_dir().join(format!("sanirc-sts-{}", std::process::id()));
        let path = dir.join("state").join("sts.toml");
        let mut s = StsPolicies::default();
        s.set("a.example", 6697, 100, 1000);
        s.save(&path, 1000).unwrap();
        let loaded: StsPolicies = crate::load(&path).unwrap().value;
        assert_eq!(loaded, s);
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, vec!["sts.toml"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
