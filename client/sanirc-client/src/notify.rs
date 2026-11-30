//! The notify list in one connection: with MONITOR the server reports the
//! nicks' coming and going (730/731); without it, they are polled with ISON
//! (`docs/client/features/presence.md#notify-list`). Only changes are
//! reported, the first state of each nick marked as such.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use sanirc_proto::{Casemapping, IrcKey, Message};

/// How often the list is polled without MONITOR.
pub const ISON_INTERVAL: Duration = Duration::from_secs(30);
/// Keep MONITOR and ISON lines comfortably short.
const LINE_BUDGET: usize = 400;

/// A nick of the list came online or went offline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub nick: Vec<u8>,
    /// `user@host`, when the server said (MONITOR does).
    pub userhost: Option<Vec<u8>>,
    pub online: bool,
    /// The first state known for this nick on this connection.
    pub initial: bool,
}

#[derive(Debug, Default)]
pub struct Notify {
    /// As configured (and changed since).
    nicks: Vec<String>,
    /// The state last reported per nick.
    known: HashMap<IrcKey, bool>,
    /// Registered: watching.
    active: bool,
    /// Using MONITOR rather than ISON.
    monitor: bool,
    next_poll: Option<Instant>,
    /// Our ISON lines waiting for their 303, with the nicks each asked about.
    polls: VecDeque<Vec<String>>,
}

impl Notify {
    pub fn new(nicks: Vec<String>) -> Self {
        Self {
            nicks,
            ..Self::default()
        }
    }

    /// Registration is done. `monitor`: the server's MONITOR limit if it has
    /// MONITOR (`Some(None)`: no limit given). Returns the lines to send.
    pub fn start(&mut self, monitor: Option<Option<usize>>, now: Instant) -> Vec<Message> {
        self.active = true;
        match monitor {
            Some(limit) => {
                self.monitor = true;
                let nicks: Vec<String> = match limit {
                    Some(limit) => self.nicks.iter().take(limit).cloned().collect(),
                    None => self.nicks.clone(),
                };
                lines("MONITOR", Some("+"), &nicks, ',')
            }
            None => {
                self.monitor = false;
                self.next_poll = Some(now);
                self.poll(now)
            }
        }
    }

    /// The connection is gone: everything unknown again.
    pub fn stop(&mut self) {
        self.active = false;
        self.known.clear();
        self.polls.clear();
        self.next_poll = None;
    }

    pub fn add(&mut self, nick: &str, cm: Casemapping, now: Instant) -> Vec<Message> {
        let k = cm.key(nick.as_bytes());
        if self.nicks.iter().any(|n| cm.key(n.as_bytes()) == k) {
            return Vec::new();
        }
        self.nicks.push(nick.to_string());
        if !self.active {
            return Vec::new();
        }
        if self.monitor {
            lines("MONITOR", Some("+"), &[nick.to_string()], ',')
        } else {
            // Ask now rather than at the next round.
            self.next_poll = Some(now);
            Vec::new()
        }
    }

    pub fn remove(&mut self, nick: &str, cm: Casemapping) -> Vec<Message> {
        let k = cm.key(nick.as_bytes());
        let before = self.nicks.len();
        self.nicks.retain(|n| cm.key(n.as_bytes()) != k);
        self.known.remove(&k);
        if self.nicks.len() == before || !self.active || !self.monitor {
            return Vec::new();
        }
        lines("MONITOR", Some("-"), &[nick.to_string()], ',')
    }

    /// When [`poll`](Self::poll) has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        self.next_poll.filter(|_| self.active && !self.monitor)
    }

    /// The ISON lines due now, if any.
    pub fn poll(&mut self, now: Instant) -> Vec<Message> {
        if self.deadline().is_none_or(|due| now < due) {
            return Vec::new();
        }
        self.next_poll = Some(now + ISON_INTERVAL);
        // Answers still missing from last time are given up.
        self.polls.clear();
        let mut out = Vec::new();
        for chunk in chunks(&self.nicks) {
            out.extend(lines("ISON", None, &chunk, ' '));
            self.polls.push_back(chunk);
        }
        out
    }

    /// `730` (online, `nick!user@host,…`) or `731` (offline, `nick,…`).
    pub fn monitored(&mut self, list: &[u8], online: bool, cm: Casemapping) -> Vec<Change> {
        let mut out = Vec::new();
        for entry in list.split(|&b| b == b',').filter(|e| !e.is_empty()) {
            let (nick, userhost) = match entry.iter().position(|&b| b == b'!') {
                Some(i) => (&entry[..i], Some(entry[i + 1..].to_vec())),
                None => (entry, None),
            };
            out.extend(self.observe(nick, userhost, online, cm));
        }
        out
    }

    /// A `303` reply (`nick nick …` online). `None` if it doesn't answer one
    /// of our polls (the user typed ISON).
    pub fn ison(&mut self, list: &[u8], cm: Casemapping) -> Option<Vec<Change>> {
        let asked = self.polls.pop_front()?;
        let present: Vec<IrcKey> = list
            .split(|&b| b == b' ')
            .filter(|n| !n.is_empty())
            .map(|n| cm.key(n))
            .collect();
        let mut out = Vec::new();
        for nick in asked {
            let online = present.contains(&cm.key(nick.as_bytes()));
            out.extend(self.observe(nick.as_bytes(), None, online, cm));
        }
        Some(out)
    }

    /// Note a nick's state; a change (for a nick of the list) if it is new.
    fn observe(
        &mut self,
        nick: &[u8],
        userhost: Option<Vec<u8>>,
        online: bool,
        cm: Casemapping,
    ) -> Option<Change> {
        let k = cm.key(nick);
        if !self.nicks.iter().any(|n| cm.key(n.as_bytes()) == k) {
            return None;
        }
        let before = self.known.insert(k, online);
        (before != Some(online)).then(|| Change {
            nick: nick.to_vec(),
            userhost,
            online,
            initial: before.is_none(),
        })
    }
}

/// Nicks in groups that fit a line.
fn chunks(nicks: &[String]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut len = 0;
    for nick in nicks {
        match out.last_mut() {
            Some(chunk) if len + 1 + nick.len() <= LINE_BUDGET => {
                chunk.push(nick.clone());
                len += 1 + nick.len();
            }
            _ => {
                out.push(vec![nick.clone()]);
                len = nick.len();
            }
        }
    }
    out
}

/// `VERB [first] a<sep>b…`, split into lines that fit.
fn lines(verb: &str, first: Option<&str>, nicks: &[String], sep: char) -> Vec<Message> {
    chunks(nicks)
        .into_iter()
        .map(|chunk| {
            let mut params: Vec<String> = first.map(String::from).into_iter().collect();
            if sep == ',' {
                params.push(chunk.join(","));
            } else {
                params.extend(chunk);
            }
            Message::new(verb, params)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CM: Casemapping = Casemapping::Rfc1459;

    fn texts(msgs: &[Message]) -> Vec<String> {
        msgs.iter()
            .map(|m| {
                let b = m.encode().unwrap();
                String::from_utf8(b).unwrap().trim_end().to_string()
            })
            .collect()
    }

    #[test]
    fn monitor_reports_changes_only() {
        let t0 = Instant::now();
        let mut n = Notify::new(vec!["bob".into(), "carol".into(), "dave".into()]);
        assert_eq!(texts(&n.start(Some(Some(2)), t0)), ["MONITOR + bob,carol"]);
        assert_eq!(n.deadline(), None);
        let first = n.monitored(b"Bob!~b@h,stranger!~s@h", true, CM);
        assert_eq!(
            first,
            [Change {
                nick: b"Bob".to_vec(),
                userhost: Some(b"~b@h".to_vec()),
                online: true,
                initial: true
            }]
        );
        // The same again: nothing; then offline.
        assert!(n.monitored(b"bob!~b@h", true, CM).is_empty());
        assert!(!n.monitored(b"bob", false, CM)[0].online);
        assert_eq!(texts(&n.add("erin", CM, t0)), ["MONITOR + erin"]);
        assert!(n.add("ERIN", CM, t0).is_empty());
        assert_eq!(texts(&n.remove("carol", CM)), ["MONITOR - carol"]);
        // After a disconnect, states are new again.
        n.stop();
        assert!(n.monitored(b"bob", false, CM)[0].initial);
    }

    #[test]
    fn ison_polls_every_interval() {
        let t0 = Instant::now();
        let mut n = Notify::new(vec!["bob".into(), "carol".into()]);
        assert_eq!(texts(&n.start(None, t0)), ["ISON bob carol"]);
        assert_eq!(n.deadline(), Some(t0 + ISON_INTERVAL));
        let changes = n.ison(b"BOB", CM).unwrap();
        assert_eq!(changes.len(), 2);
        assert!(changes[0].online && changes[0].initial);
        assert!(!changes[1].online && changes[1].initial);
        // A 303 nobody of ours asked for.
        assert!(n.ison(b"bob", CM).is_none());
        assert!(n.poll(t0 + Duration::from_secs(10)).is_empty());
        assert_eq!(texts(&n.poll(t0 + ISON_INTERVAL)), ["ISON bob carol"]);
        let changes = n.ison(b"carol", CM).unwrap();
        assert_eq!(changes.len(), 2);
        assert!(!changes[0].online && !changes[0].initial);
        assert!(changes[1].online);
        // Added while connected: asked at once.
        n.add("dave", CM, t0 + ISON_INTERVAL);
        assert_eq!(texts(&n.poll(t0 + ISON_INTERVAL)), ["ISON bob carol dave"]);
    }
}
