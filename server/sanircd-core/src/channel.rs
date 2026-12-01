//! One channel: members with their ranks, topic, modes, bans and invites.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::mask::Mask;
use crate::modes;
use crate::module::{BanInfo, ChannelState, TopicInfo};
use crate::rank::Ranks;
use crate::server::UserId;

pub struct Topic {
    pub text: String,
    /// `nick!user@host` of whoever set it.
    pub setter: String,
    pub set_at: i64,
}

pub struct ListEntry {
    /// The normalized text, as listed and saved.
    pub mask: String,
    pub parsed: Mask,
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
    /// Ban exceptions (`+e`).
    pub excepts: Vec<ListEntry>,
    /// Invite exceptions (`+I`).
    pub invex: Vec<ListEntry>,
    /// Members in connection order, with their ranks.
    pub members: BTreeMap<UserId, Ranks>,
    /// Clients invited and not yet joined: they get past `+i`.
    pub invites: HashSet<UserId>,
    /// A module (ChanServ) keeps it: nobody gets operator for creating it,
    /// and its state is saved when it changes.
    pub registered: bool,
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
            excepts: Vec::new(),
            invex: Vec::new(),
            members: BTreeMap::new(),
            invites: HashSet::new(),
            registered: false,
        }
    }

    /// Take over saved state (from a module's template). Unknown flag
    /// letters are ignored.
    pub fn restore(&mut self, state: ChannelState) {
        self.topic = state.topic.map(|t| Topic {
            text: t.text,
            setter: t.setter,
            set_at: t.set_at,
        });
        self.flags = state
            .flags
            .bytes()
            .filter(|&f| modes::by_letter(f).is_some_and(|m| m.kind == modes::Kind::Flag))
            .collect();
        self.key = state.key.filter(|k| !k.is_empty());
        self.limit = state.limit.filter(|&l| l > 0);
        self.bans = entries(state.bans);
        self.excepts = entries(state.excepts);
        self.invex = entries(state.invex);
    }

    /// The state worth saving: topic, flags, key, limit, bans.
    pub fn state(&self) -> ChannelState {
        ChannelState {
            topic: self.topic.as_ref().map(|t| TopicInfo {
                text: t.text.clone(),
                setter: t.setter.clone(),
                set_at: t.set_at,
            }),
            flags: self.flags.iter().map(|&f| f as char).collect(),
            key: self.key.clone(),
            limit: self.limit,
            bans: infos(&self.bans),
            excepts: infos(&self.excepts),
            invex: infos(&self.invex),
        }
    }

    /// A list mode's entries (`b`, `e`, `I`).
    pub fn list(&self, letter: u8) -> &Vec<ListEntry> {
        match letter {
            modes::EXCEPT => &self.excepts,
            modes::INVEX => &self.invex,
            _ => &self.bans,
        }
    }

    pub fn list_mut(&mut self, letter: u8) -> &mut Vec<ListEntry> {
        match letter {
            modes::EXCEPT => &mut self.excepts,
            modes::INVEX => &mut self.invex,
            _ => &mut self.bans,
        }
    }

    /// Entries in all lists, against the shared `MAXLIST` limit.
    pub fn list_entries(&self) -> usize {
        self.bans.len() + self.excepts.len() + self.invex.len()
    }

    /// Matches a `+I` entry: gets past `+i` without an invite. `prefixes`
    /// are the user's [`ban_prefixes`](crate::user::User::ban_prefixes).
    pub fn invite_exempt(&self, prefixes: &[String]) -> bool {
        let hit = |e: &ListEntry| prefixes.iter().any(|p| e.parsed.matches_prefix(p));
        self.invex.iter().any(hit)
    }

    pub fn has(&self, flag: u8) -> bool {
        self.flags.contains(&flag)
    }

    pub fn ranks(&self, id: UserId) -> Option<Ranks> {
        self.members.get(&id).copied()
    }

    pub fn is_member(&self, id: UserId) -> bool {
        self.members.contains_key(&id)
    }

    /// Banned (`+b`) and not excepted (`+e`), with any of the user's
    /// [`ban_prefixes`](crate::user::User::ban_prefixes).
    pub fn is_banned(&self, prefixes: &[String]) -> bool {
        let hit = |e: &ListEntry| prefixes.iter().any(|p| e.parsed.matches_prefix(p));
        self.bans.iter().any(hit) && !self.excepts.iter().any(hit)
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

/// Saved list entries; ones saved before masks were checked stay plain
/// wildcards.
fn entries(saved: Vec<BanInfo>) -> Vec<ListEntry> {
    saved
        .into_iter()
        .map(|b| {
            let parsed = Mask::parse_channel(&b.mask).unwrap_or_else(|_| Mask::glob_ban(&b.mask));
            ListEntry {
                mask: parsed.to_string(),
                parsed,
                setter: b.setter,
                set_at: b.set_at,
            }
        })
        .collect()
}

fn infos(list: &[ListEntry]) -> Vec<BanInfo> {
    list.iter()
        .map(|b| BanInfo {
            mask: b.mask.clone(),
            setter: b.setter.clone(),
            set_at: b.set_at,
        })
        .collect()
}
