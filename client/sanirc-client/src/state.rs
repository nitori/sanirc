use std::collections::{BTreeMap, BTreeSet, HashMap};

use jiff::Timestamp;
use sanirc_proto::{Casemapping, ISupport, IrcKey};

/// A user we share at least one channel with (or ourselves).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct User {
    pub nick: Vec<u8>,
    pub user: Option<Vec<u8>>,
    pub host: Option<Vec<u8>>,
    pub account: Option<Vec<u8>>,
    pub realname: Option<Vec<u8>>,
    pub away: Option<Vec<u8>>,
}

/// Membership of a user in a channel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Member {
    /// Status mode letters, highest rank first (e.g. `ov`).
    pub modes: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Channel {
    /// Original name bytes, as the server sent them.
    pub name: Vec<u8>,
    pub topic: Option<Vec<u8>>,
    pub topic_setter: Option<Vec<u8>>,
    pub topic_time: Option<Timestamp>,
    /// Non-list modes with their argument, if any.
    pub modes: BTreeMap<u8, Option<Vec<u8>>>,
    /// Keyed by folded nick.
    pub members: HashMap<IrcKey, Member>,
}

/// Connection state, readable by the application.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub nick: Vec<u8>,
    pub registered: bool,
    pub isupport: ISupport,
    /// Enabled capabilities.
    pub caps: BTreeSet<String>,
    /// Capabilities offered by the server, with values.
    pub offered_caps: BTreeMap<String, Option<String>>,
    pub user_modes: BTreeSet<u8>,
    /// User modes the server has (`004`).
    pub server_user_modes: BTreeSet<u8>,
    pub(crate) channels: HashMap<IrcKey, Channel>,
    pub(crate) users: HashMap<IrcKey, User>,
}

impl State {
    pub fn casemapping(&self) -> Casemapping {
        self.isupport.casemapping()
    }

    pub fn key(&self, name: &[u8]) -> IrcKey {
        self.casemapping().key(name)
    }

    pub fn is_me(&self, nick: &[u8]) -> bool {
        self.casemapping().eq(&self.nick, nick)
    }

    pub fn has_cap(&self, cap: &str) -> bool {
        self.caps.contains(cap)
    }

    pub fn channel(&self, name: &[u8]) -> Option<&Channel> {
        self.channels.get(&self.key(name))
    }

    pub fn channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.values()
    }

    pub fn user(&self, nick: &[u8]) -> Option<&User> {
        self.users.get(&self.key(nick))
    }

    /// Ourselves, once known (user and host from `001`, `900`, `396`, our
    /// own JOIN or CHGHOST).
    pub fn me(&self) -> Option<&User> {
        self.user(&self.nick)
    }

    /// Our user modes as `+ix`; empty without any.
    pub fn user_mode_string(&self) -> String {
        if self.user_modes.is_empty() {
            return String::new();
        }
        let letters: String = self.user_modes.iter().map(|&m| m as char).collect();
        format!("+{letters}")
    }

    /// Members of a channel as `(user, member)` pairs.
    pub fn members<'a>(&'a self, channel: &[u8]) -> Vec<(&'a User, &'a Member)> {
        let Some(chan) = self.channel(channel) else {
            return Vec::new();
        };
        chan.members
            .iter()
            .filter_map(|(k, m)| self.users.get(k).map(|u| (u, m)))
            .collect()
    }

    pub(crate) fn channel_mut(&mut self, name: &[u8]) -> Option<&mut Channel> {
        let key = self.key(name);
        self.channels.get_mut(&key)
    }

    pub(crate) fn user_entry(&mut self, nick: &[u8]) -> &mut User {
        let key = self.key(nick);
        let user = self.users.entry(key).or_default();
        if user.nick.is_empty() || user.nick != nick {
            user.nick = nick.to_vec();
        }
        user
    }

    /// Names of channels containing the user.
    pub(crate) fn channels_of(&self, nick: &[u8]) -> Vec<Vec<u8>> {
        let key = self.key(nick);
        let mut names: Vec<Vec<u8>> = self
            .channels
            .values()
            .filter(|c| c.members.contains_key(&key))
            .map(|c| c.name.clone())
            .collect();
        names.sort();
        names
    }

    /// Forget users that are in no channel (except ourselves).
    pub(crate) fn prune_user(&mut self, nick: &[u8]) {
        let key = self.key(nick);
        if self.is_me(nick) {
            return;
        }
        if !self.channels.values().any(|c| c.members.contains_key(&key)) {
            self.users.remove(&key);
        }
    }

    pub(crate) fn prune_all_users(&mut self) {
        let me = self.key(&self.nick);
        let channels = &self.channels;
        self.users
            .retain(|k, _| *k == me || channels.values().any(|c| c.members.contains_key(k)));
    }

    /// Re-key all maps after the casemapping changed.
    pub(crate) fn rekey(&mut self) {
        let cm = self.casemapping();
        let users = std::mem::take(&mut self.users);
        // Member maps share the users' (old) keys; resolve them to real nicks.
        let nick_of: HashMap<IrcKey, Vec<u8>> = users
            .iter()
            .map(|(k, u)| (k.clone(), u.nick.clone()))
            .collect();
        self.users = users.into_values().map(|u| (cm.key(&u.nick), u)).collect();

        let channels = std::mem::take(&mut self.channels);
        self.channels = channels
            .into_values()
            .map(|mut c| {
                c.members = std::mem::take(&mut c.members)
                    .into_iter()
                    .map(|(old_key, m)| {
                        let nick = nick_of
                            .get(&old_key)
                            .cloned()
                            .unwrap_or_else(|| old_key.as_bytes().to_vec());
                        (cm.key(&nick), m)
                    })
                    .collect();
                (cm.key(&c.name), c)
            })
            .collect();
    }
}
