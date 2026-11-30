//! Registered channels, in memory: loaded from the store at startup and
//! kept in step with it, like the accounts.

use std::collections::{BTreeMap, HashMap, HashSet};

use sanircd_core::{BanInfo, ChannelState, TopicInfo, casefold};
use sanircd_store::{AccessRecord, BanRecord, ChannelRecord, TopicRecord};

/// A role on a channel's access list; each gives one rank on join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Voice,
    Halfop,
    Op,
    Admin,
    Owner,
}

impl Role {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "voice" => Some(Role::Voice),
            "halfop" => Some(Role::Halfop),
            "op" => Some(Role::Op),
            "admin" => Some(Role::Admin),
            "owner" | "founder" => Some(Role::Owner),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Voice => "voice",
            Role::Halfop => "halfop",
            Role::Op => "op",
            Role::Admin => "admin",
            Role::Owner => "owner",
        }
    }

    /// The channel mode of the rank it gives.
    pub fn letter(self) -> u8 {
        match self {
            Role::Voice => b'v',
            Role::Halfop => b'h',
            Role::Op => b'o',
            Role::Admin => b'a',
            Role::Owner => b'q',
        }
    }
}

pub struct Access {
    /// The account's name as registered.
    pub account: String,
    pub role: Role,
    pub added_by: String,
    pub added_at: i64,
}

pub struct RegChannel {
    pub name: String,
    /// The founder's account name.
    pub founder: String,
    pub registered: i64,
    /// What it remembers: topic, modes, bans.
    pub state: ChannelState,
    /// By account (casefolded). The founder is in it as owner.
    pub access: BTreeMap<String, Access>,
}

impl RegChannel {
    /// An account's role; the founder is always owner.
    pub fn role(&self, account: &str) -> Option<Role> {
        if casefold(account) == casefold(&self.founder) {
            return Some(Role::Owner);
        }
        self.access.get(&casefold(account)).map(|a| a.role)
    }
}

#[derive(Default)]
pub struct Channels {
    by_key: HashMap<String, RegChannel>,
    pending: HashSet<String>,
}

impl Channels {
    pub fn load(records: Vec<ChannelRecord>) -> Self {
        Self {
            by_key: records
                .into_iter()
                .map(|r| (casefold(&r.name), from_record(r)))
                .collect(),
            pending: HashSet::new(),
        }
    }

    pub fn get(&self, name: &str) -> Option<&RegChannel> {
        self.by_key.get(&casefold(name))
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut RegChannel> {
        self.by_key.get_mut(&casefold(name))
    }

    /// Reserve a name for a registration in progress. False if taken.
    pub fn reserve(&mut self, name: &str) -> bool {
        let key = casefold(name);
        !self.by_key.contains_key(&key) && self.pending.insert(key)
    }

    pub fn taken(&self, name: &str) -> bool {
        let key = casefold(name);
        self.by_key.contains_key(&key) || self.pending.contains(&key)
    }

    pub fn activate(&mut self, channel: RegChannel) {
        let key = casefold(&channel.name);
        self.pending.remove(&key);
        self.by_key.insert(key, channel);
    }

    pub fn release(&mut self, name: &str) {
        self.pending.remove(&casefold(name));
    }

    pub fn remove(&mut self, name: &str) -> Option<RegChannel> {
        self.by_key.remove(&casefold(name))
    }

    /// An account is gone: the channels it founded go with it (the store
    /// cascades the same way), and it leaves every access list. The names
    /// of the dropped channels.
    pub fn account_dropped(&mut self, account: &str) -> Vec<String> {
        let key = casefold(account);
        let founded: Vec<String> = self
            .by_key
            .iter()
            .filter(|(_, c)| casefold(&c.founder) == key)
            .map(|(k, _)| k.clone())
            .collect();
        let names = founded
            .iter()
            .filter_map(|k| self.by_key.remove(k))
            .map(|c| c.name)
            .collect();
        for channel in self.by_key.values_mut() {
            channel.access.remove(&key);
        }
        names
    }
}

fn from_record(r: ChannelRecord) -> RegChannel {
    let access = r
        .access
        .into_iter()
        .filter_map(|a| {
            let role = Role::parse(&a.role)?;
            Some((
                casefold(&a.account),
                Access {
                    account: a.account,
                    role,
                    added_by: a.added_by,
                    added_at: a.added_at,
                },
            ))
        })
        .collect();
    RegChannel {
        name: r.name,
        founder: r.founder,
        registered: r.registered,
        state: state_from_store(r.state),
        access,
    }
}

pub fn state_from_store(s: sanircd_store::ChannelState) -> ChannelState {
    ChannelState {
        topic: s.topic.map(|t| TopicInfo {
            text: t.text,
            setter: t.setter,
            set_at: t.set_at,
        }),
        flags: s.modes,
        key: s.key,
        limit: s.limit.map(|l| l as usize),
        bans: s.bans.into_iter().map(ban_info).collect(),
        excepts: s.excepts.into_iter().map(ban_info).collect(),
        invex: s.invex.into_iter().map(ban_info).collect(),
    }
}

fn ban_info(b: BanRecord) -> BanInfo {
    BanInfo {
        mask: b.mask,
        setter: b.setter,
        set_at: b.set_at,
    }
}

fn ban_record(b: &BanInfo) -> BanRecord {
    BanRecord {
        mask: b.mask.clone(),
        setter: b.setter.clone(),
        set_at: b.set_at,
    }
}

pub fn state_to_store(s: &ChannelState) -> sanircd_store::ChannelState {
    sanircd_store::ChannelState {
        topic: s.topic.as_ref().map(|t| TopicRecord {
            text: t.text.clone(),
            setter: t.setter.clone(),
            set_at: t.set_at,
        }),
        modes: s.flags.clone(),
        key: s.key.clone(),
        limit: s.limit.and_then(|l| u32::try_from(l).ok()),
        bans: s.bans.iter().map(ban_record).collect(),
        excepts: s.excepts.iter().map(ban_record).collect(),
        invex: s.invex.iter().map(ban_record).collect(),
    }
}

/// The store's form of a new registration.
pub fn record_of(channel: &RegChannel) -> ChannelRecord {
    ChannelRecord {
        name: channel.name.clone(),
        founder: channel.founder.clone(),
        registered: channel.registered,
        state: state_to_store(&channel.state),
        access: channel
            .access
            .values()
            .map(|a| AccessRecord {
                account: a.account.clone(),
                role: a.role.name().into(),
                added_by: a.added_by.clone(),
                added_at: a.added_at,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles() {
        assert!(Role::Owner > Role::Admin && Role::Op > Role::Halfop && Role::Halfop > Role::Voice);
        assert_eq!(Role::parse("OP"), Some(Role::Op));
        assert_eq!(Role::parse("founder"), Some(Role::Owner));
        assert_eq!(Role::parse("king"), None);
        assert_eq!(Role::Admin.letter(), b'a');
    }
}
