//! A user: the identity others see (nick, hostmask, account, channels),
//! as opposed to the connection(s) behind it.

use std::net::IpAddr;
use std::time::Instant;

use sanirc_proto::IrcKey;

use crate::server::{SessionId, UserId};

pub struct User {
    pub id: UserId,
    pub nick: Option<String>,
    /// The user name with `~` in front, set by `USER`.
    pub user: Option<String>,
    pub realname: String,
    /// The host others see.
    pub host: String,
    /// The real host: the confirmed name from reverse DNS, else the address.
    /// Server bans and operator masks match this (and `ip`).
    pub real_host: String,
    /// The address connected from; `None` for pseudo-users.
    pub ip: Option<IpAddr>,
    /// User mode `+x`: others see a cloak instead of the real host.
    pub cloaked: bool,
    /// The cloaks this user has (with cloaking configured): of its address
    /// and of its host name (if it has one). Channel bans match both.
    pub ip_cloak: Option<String>,
    pub host_cloak: Option<String>,
    /// The account logged into, set by a module (services).
    pub account: Option<String>,
    /// Registration is complete: the user is visible to others.
    pub registered: bool,
    pub away: Option<String>,
    /// User mode `+i`.
    pub invisible: bool,
    /// An operator (user mode `+o`), with the `[[oper]]` entry it used.
    pub oper: Option<String>,
    /// User mode `+s`: gets server notices (operators only).
    pub snotices: bool,
    /// User mode `+w`: gets WALLOPS.
    pub wallops: bool,
    /// Nicks this user MONITORs, as given.
    pub monitoring: Vec<String>,
    /// When this user last KNOCKed on each channel (pruned after a minute).
    pub knocks: Vec<(IrcKey, Instant)>,
    /// Channels joined, in join order.
    pub channels: Vec<IrcKey>,
    /// The connections behind this user; empty for pseudo-users.
    pub sessions: Vec<SessionId>,
    /// Registration time (Unix seconds), for WHOIS.
    pub signon: i64,
    /// When the user last sent a message, for WHOIS idle time.
    pub last_active: Instant,
    /// A pseudo-user (NickServ, …) owned by this module.
    pub pseudo: Option<usize>,
}

impl User {
    pub fn new(id: UserId, host: String, now: Instant) -> Self {
        Self {
            id,
            nick: None,
            user: None,
            realname: String::new(),
            real_host: host.clone(),
            host,
            ip: None,
            cloaked: false,
            ip_cloak: None,
            host_cloak: None,
            account: None,
            registered: false,
            away: None,
            invisible: false,
            oper: None,
            snotices: false,
            wallops: false,
            monitoring: Vec::new(),
            knocks: Vec::new(),
            channels: Vec::new(),
            sessions: Vec::new(),
            signon: 0,
            last_active: now,
            pseudo: None,
        }
    }

    /// The nick, or `*` before one is set (the target of numerics).
    pub fn nick(&self) -> &str {
        self.nick.as_deref().unwrap_or("*")
    }

    pub fn user(&self) -> &str {
        self.user.as_deref().unwrap_or("~user")
    }

    /// `nick!user@host`, the source of the user's lines.
    pub fn prefix(&self) -> String {
        format!("{}!{}@{}", self.nick(), self.user(), self.host)
    }

    /// `+` and the user's mode letters, as in `221`.
    pub fn mode_letters(&self) -> String {
        let mut letters = String::from("+");
        for (on, letter) in [
            (self.invisible, 'i'),
            (self.oper.is_some(), 'o'),
            (self.snotices, 's'),
            (self.wallops, 'w'),
            (self.cloaked, 'x'),
        ] {
            if on {
                letters.push(letter);
            }
        }
        letters
    }

    /// `nick!user@host` with every host the user can be known by: the shown
    /// one, the real host and address, and each cloak. Channel bans,
    /// exceptions and invite exceptions match any of them, so a ban on an
    /// address or a cloak works whatever the user shows.
    pub fn ban_prefixes(&self) -> Vec<String> {
        let mut hosts: Vec<String> = vec![self.host.clone(), self.real_host.clone()];
        hosts.extend(self.ip.map(host_of));
        hosts.extend(self.ip_cloak.iter().cloned());
        hosts.extend(self.host_cloak.iter().cloned());
        let mut seen = Vec::new();
        for h in hosts {
            if !seen.contains(&h) {
                seen.push(h);
            }
        }
        seen.into_iter()
            .map(|h| format!("{}!{}@{h}", self.nick(), self.user()))
            .collect()
    }

    /// Whether a strict `user@host` mask (K-line, operator host) matches
    /// the real user: its real host or its address, whatever others see.
    pub fn matches_real(&self, mask: &crate::mask::Mask) -> bool {
        let user = self.user.as_deref().unwrap_or("*");
        mask.matches_userhost(user, &self.real_host)
            || self
                .ip
                .is_some_and(|ip| mask.matches_userhost(user, &host_of(ip)))
    }
}

/// The host shown for an address: IPv4-mapped IPv6 as IPv4, and a `0` in
/// front of IPv6 that would start with `:` (not allowed at the start of a
/// parameter).
pub fn host_of(ip: IpAddr) -> String {
    let text = ip.to_canonical().to_string();
    if text.starts_with(':') {
        format!("0{text}")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(host_of("192.0.2.1".parse().unwrap()), "192.0.2.1");
        assert_eq!(host_of("::1".parse().unwrap()), "0::1");
        assert_eq!(host_of("::ffff:192.0.2.1".parse().unwrap()), "192.0.2.1");
        assert_eq!(host_of("2001:db8::1".parse().unwrap()), "2001:db8::1");
    }
}
