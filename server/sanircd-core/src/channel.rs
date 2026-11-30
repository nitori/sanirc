//! One channel: members with their ranks, topic, modes, bans and invites.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::mask;
use crate::modes;
use crate::rank::Ranks;
use crate::server::ClientId;

pub struct Topic {
    pub text: String,
    /// `nick!user@host` of whoever set it.
    pub setter: String,
    pub set_at: i64,
}

pub struct ListEntry {
    pub mask: String,
    pub setter: String,
    pub set_at: i64,
}

pub struct Channel {
    /// The name as first joined (its case is kept).
    pub name: String,
    pub created: i64,
    pub topic: Option<Topic>,
    /// Flag modes that are set (`n`, `t`, …).
    pub flags: BTreeSet<u8>,
    pub key: Option<String>,
    pub limit: Option<usize>,
    pub bans: Vec<ListEntry>,
    /// Members in connection order, with their ranks.
    pub members: BTreeMap<ClientId, Ranks>,
    /// Clients invited and not yet joined: they get past `+i`.
    pub invites: HashSet<ClientId>,
}

impl Channel {
    pub fn new(name: String, created: i64) -> Self {
        Self {
            name,
            created,
            topic: None,
            flags: modes::DEFAULT_MODES.iter().copied().collect(),
            key: None,
            limit: None,
            bans: Vec::new(),
            members: BTreeMap::new(),
            invites: HashSet::new(),
        }
    }

    pub fn has(&self, flag: u8) -> bool {
        self.flags.contains(&flag)
    }

    pub fn ranks(&self, id: ClientId) -> Option<Ranks> {
        self.members.get(&id).copied()
    }

    pub fn is_member(&self, id: ClientId) -> bool {
        self.members.contains_key(&id)
    }

    pub fn is_banned(&self, prefix: &str) -> bool {
        self.bans.iter().any(|b| mask::matches(&b.mask, prefix))
    }

    /// `+imnst` plus `k`/`l` and their parameters, as for `324`. The key is
    /// only shown to members.
    pub fn mode_string(&self, show_key: bool) -> Vec<String> {
        let mut letters = String::from("+");
        letters.extend(self.flags.iter().map(|&f| f as char));
        let mut params = Vec::new();
        if let Some(key) = &self.key {
            letters.push(modes::KEY as char);
            params.push(if show_key { key.clone() } else { "*".into() });
        }
        if let Some(limit) = self.limit {
            letters.push(modes::LIMIT as char);
            params.push(limit.to_string());
        }
        let mut out = vec![letters];
        out.extend(params);
        out
    }
}
