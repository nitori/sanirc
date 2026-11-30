//! Replies to commands the user typed. Without `labeled-response` the server
//! doesn't say which command a numeric answers, so each typed command that
//! has replies is remembered with the buffer it was typed in, and numerics are
//! matched to it by kind until its last reply (`docs/client/features/buffers.md`,
//! "Numerics and command replies").
//!
//! Replies the server sends on its own (the MOTD on connect, the names on
//! join) match nothing and stay in the server buffer.

use std::collections::VecDeque;
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

/// A command waiting this long without any reply is forgotten (its server
/// sent no end numeric, or the command failed without one).
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

const ERR_UNKNOWNCOMMAND: u16 = 421;
const ERR_NEEDMOREPARAMS: u16 = 461;

/// The numerics answering one kind of command.
struct ReplyKind {
    /// Numerics belonging to the reply.
    replies: &'static [RangeInclusive<u16>],
    /// Numerics that end it (also part of it).
    end: &'static [u16],
}

impl ReplyKind {
    fn matches(&self, n: u16) -> bool {
        self.end.contains(&n) || self.replies.iter().any(|r| r.contains(&n))
    }
}

const fn one(n: u16) -> RangeInclusive<u16> {
    n..=n
}

const WHOIS: ReplyKind = ReplyKind {
    replies: &[
        one(276),  // RPL_WHOISCERTFP
        one(301),  // RPL_AWAY
        one(307),  // RPL_WHOISREGNICK
        311..=313, // RPL_WHOISUSER, RPL_WHOISSERVER, RPL_WHOISOPERATOR
        one(317),  // RPL_WHOISIDLE
        319..=320, // RPL_WHOISCHANNELS, RPL_WHOISSPECIAL
        one(330),  // RPL_WHOISACCOUNT
        one(335),  // RPL_WHOISBOT
        one(338),  // RPL_WHOISACTUALLY
        378..=379, // RPL_WHOISHOST, RPL_WHOISMODES
        one(671),  // RPL_WHOISSECURE
        401..=402, // ERR_NOSUCHNICK, ERR_NOSUCHSERVER
        one(431),  // ERR_NONICKNAMEGIVEN
    ],
    end: &[318], // RPL_ENDOFWHOIS
};

const WHOWAS: ReplyKind = ReplyKind {
    replies: &[
        one(312),
        one(314), // RPL_WHOWASUSER
        one(330),
        one(338),
        one(406), // ERR_WASNOSUCHNICK
        one(431),
    ],
    end: &[369], // RPL_ENDOFWHOWAS
};

const WHO: ReplyKind = ReplyKind {
    replies: &[one(352), one(354)], // RPL_WHOREPLY, RPL_WHOSPCRPL
    end: &[315],                    // RPL_ENDOFWHO
};

const NAMES: ReplyKind = ReplyKind {
    replies: &[one(353)],
    end: &[366],
};

const MOTD: ReplyKind = ReplyKind {
    replies: &[one(372), one(375)],
    end: &[376, 422], // RPL_ENDOFMOTD, ERR_NOMOTD
};

const LUSERS: ReplyKind = ReplyKind {
    replies: &[251..=255, 265..=266],
    end: &[266], // RPL_GLOBALUSERS, the last one when sent
};

const LIST: ReplyKind = ReplyKind {
    replies: &[one(321), one(322)],
    end: &[323],
};

const LINKS: ReplyKind = ReplyKind {
    replies: &[one(364)],
    end: &[365],
};

const STATS: ReplyKind = ReplyKind {
    replies: &[211..=250, one(481)], // the RPL_STATS* range, ERR_NOPRIVILEGES
    end: &[219],                     // RPL_ENDOFSTATS
};

const INFO: ReplyKind = ReplyKind {
    replies: &[one(371)],
    end: &[374],
};

const ADMIN: ReplyKind = ReplyKind {
    replies: &[one(256), one(257), one(258)],
    end: &[259, 423], // RPL_ADMINEMAIL, ERR_NOADMININFO
};

const MONITOR_LIST: ReplyKind = ReplyKind {
    replies: &[one(732)], // RPL_MONLIST
    end: &[733],          // RPL_ENDOFMONLIST
};

const HELP: ReplyKind = ReplyKind {
    replies: &[one(704), one(705)],
    end: &[706, 524], // RPL_ENDOFHELP, ERR_HELPNOTFOUND
};

const INVITE: ReplyKind = ReplyKind {
    replies: &[one(336)], // RPL_INVITELIST (INVITE without arguments)
    end: &[341, 337],     // RPL_INVITING, RPL_ENDOFINVITELIST
};

const BAN_LIST: ReplyKind = ReplyKind {
    replies: &[one(367)],
    end: &[368],
};

const EXCEPT_LIST: ReplyKind = ReplyKind {
    replies: &[one(348)],
    end: &[349],
};

const INVEX_LIST: ReplyKind = ReplyKind {
    replies: &[one(346)],
    end: &[347],
};

const fn single(n: &'static [u16]) -> ReplyKind {
    ReplyKind {
        replies: &[],
        end: n,
    }
}

const TIME: ReplyKind = single(&[391]);
const VERSION: ReplyKind = single(&[351]);
const USERHOST: ReplyKind = single(&[302]);
const ISON: ReplyKind = single(&[303]);
const AWAY: ReplyKind = single(&[305, 306]); // RPL_UNAWAY, RPL_NOWAWAY
const OPER: ReplyKind = single(&[381, 464, 491]); // RPL_YOUREOPER, ERR_PASSWDMISMATCH, ERR_NOOPERHOST
const REHASH: ReplyKind = single(&[382, 481]); // RPL_REHASHING, ERR_NOPRIVILEGES
// RPL_KNOCKDLVR, ERR_TOOMANYKNOCK, ERR_CHANOPEN, ERR_KNOCKONCHAN,
// ERR_BANNEDFROMCHAN, ERR_NOSUCHCHANNEL
const KNOCK: ReplyKind = single(&[711, 712, 713, 714, 474, 403]);

/// The replies expected for a command line, if it has any.
fn kind_of(verb: &str, args: &[&str]) -> Option<&'static ReplyKind> {
    Some(match verb {
        "WHOIS" => &WHOIS,
        "WHOWAS" => &WHOWAS,
        "WHO" => &WHO,
        "NAMES" => &NAMES,
        "MOTD" => &MOTD,
        "LUSERS" => &LUSERS,
        "LIST" => &LIST,
        "LINKS" => &LINKS,
        "STATS" => &STATS,
        "INFO" => &INFO,
        "ADMIN" => &ADMIN,
        "HELP" | "HELPOP" => &HELP,
        "INVITE" => &INVITE,
        "TIME" => &TIME,
        "VERSION" => &VERSION,
        "USERHOST" => &USERHOST,
        "ISON" => &ISON,
        "AWAY" => &AWAY,
        "OPER" => &OPER,
        "REHASH" => &REHASH,
        "KNOCK" => &KNOCK,
        // MONITOR L ends with 733; +/S answers come as online/offline lines.
        "MONITOR" => match args {
            [sub] if sub.eq_ignore_ascii_case("L") => &MONITOR_LIST,
            _ => return None,
        },
        // Only list queries (`MODE #chan b`) have replies of their own; mode
        // changes show up as MODE messages wherever those go.
        "MODE" => match args {
            [_, mode] => match mode.trim_start_matches('+') {
                "b" => &BAN_LIST,
                "e" => &EXCEPT_LIST,
                "I" => &INVEX_LIST,
                _ => return None,
            },
            _ => return None,
        },
        _ => return None,
    })
}

struct Pending {
    /// The command, uppercase, for errors that name it.
    verb: String,
    kind: &'static ReplyKind,
    /// The buffer it was typed in (its target; empty: the server buffer), or
    /// `None` if that buffer isn't on this network.
    origin: Option<Vec<u8>>,
    /// When it was sent or last answered.
    last: Instant,
    /// A reply arrived since the last [`PendingReplies::prune`].
    answered: bool,
}

/// Typed commands of one connection still waiting for (more) replies, oldest
/// first. The server answers in order.
#[derive(Default)]
pub struct PendingReplies {
    queue: VecDeque<Pending>,
}

impl PendingReplies {
    /// The user sent `line` (a raw IRC line) from `origin`; remember it if it
    /// has replies.
    pub fn sent(&mut self, line: &str, origin: Option<Vec<u8>>, now: Instant) {
        let mut words = line.split_whitespace();
        let Some(verb) = words.next() else { return };
        let verb = verb.to_ascii_uppercase();
        let args: Vec<&str> = words.collect();
        if let Some(kind) = kind_of(&verb, &args) {
            self.queue.push_back(Pending {
                verb,
                kind,
                origin,
                last: now,
                answered: false,
            });
        }
    }

    /// Forget commands that have waited too long since their last reply.
    pub fn prune(&mut self, now: Instant) {
        self.queue.retain_mut(|p| {
            if std::mem::take(&mut p.answered) {
                p.last = now;
            }
            now.duration_since(p.last) < IDLE_TIMEOUT
        });
    }

    pub fn clear(&mut self) {
        self.queue.clear();
    }

    /// Numeric `n` arrived with `params` (after our nick). If it answers a
    /// typed command, returns where that command was typed (see
    /// [`Pending::origin`]); its last reply ends the wait.
    pub fn answer(&mut self, n: u16, params: &[Vec<u8>]) -> Option<Option<Vec<u8>>> {
        // "Unknown command" / "not enough parameters" name the command, and
        // end it: no other reply follows.
        if matches!(n, ERR_UNKNOWNCOMMAND | ERR_NEEDMOREPARAMS) {
            let named = params.first()?;
            let i = self
                .queue
                .iter()
                .position(|p| p.verb.as_bytes().eq_ignore_ascii_case(named))?;
            return self.queue.remove(i).map(|p| p.origin);
        }
        let i = self.queue.iter().position(|p| p.kind.matches(n))?;
        let p = &mut self.queue[i];
        p.answered = true;
        if p.kind.end.contains(&n) {
            return self.queue.remove(i).map(|p| p.origin);
        }
        Some(p.origin.clone())
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.queue.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(list: &[&str]) -> Vec<Vec<u8>> {
        list.iter().map(|p| p.as_bytes().to_vec()).collect()
    }

    fn chan() -> Option<Vec<u8>> {
        Some(b"#chan".to_vec())
    }

    #[test]
    fn whois_until_its_end() {
        let mut p = PendingReplies::default();
        let now = Instant::now();
        p.sent("whois bob", chan(), now);
        assert_eq!(p.answer(311, &params(&["bob"])), Some(chan()));
        assert_eq!(p.answer(319, &params(&["bob"])), Some(chan()));
        assert_eq!(p.answer(318, &params(&["bob"])), Some(chan()));
        assert_eq!(p.len(), 0);
        assert_eq!(p.answer(311, &params(&["bob"])), None, "unrequested");
    }

    #[test]
    fn commands_without_replies_are_not_remembered() {
        let mut p = PendingReplies::default();
        let now = Instant::now();
        p.sent("PRIVMSG #chan :hi", chan(), now);
        p.sent("MODE #chan +o bob", chan(), now);
        p.sent("", chan(), now);
        assert_eq!(p.len(), 0);
        p.sent("MODE #chan +b", chan(), now);
        assert_eq!(p.answer(367, &params(&["#chan", "*!*@x"])), Some(chan()));
        assert_eq!(p.answer(368, &params(&["#chan"])), Some(chan()));
    }

    #[test]
    fn interleaved_commands_match_by_kind() {
        let mut p = PendingReplies::default();
        let now = Instant::now();
        p.sent("WHOIS bob", chan(), now);
        p.sent("TIME", Some(Vec::new()), now);
        assert_eq!(
            p.answer(391, &params(&["srv", "noon"])),
            Some(Some(Vec::new()))
        );
        assert_eq!(p.answer(318, &params(&["bob"])), Some(chan()));
        assert_eq!(p.len(), 0);
    }

    #[test]
    fn errors_naming_the_command_end_it() {
        let mut p = PendingReplies::default();
        let now = Instant::now();
        p.sent("WHOIS", chan(), now);
        assert_eq!(
            p.answer(461, &params(&["WHOIS", "Not enough parameters"])),
            Some(chan())
        );
        assert_eq!(p.len(), 0);
        assert_eq!(p.answer(421, &params(&["FOO", "Unknown command"])), None);
    }

    #[test]
    fn idle_commands_are_forgotten_but_answered_ones_kept() {
        let mut p = PendingReplies::default();
        let t0 = Instant::now();
        p.sent("LIST", chan(), t0);
        p.sent("LUSERS", chan(), t0);
        p.prune(t0 + Duration::from_secs(20));
        assert_eq!(p.len(), 2);
        assert!(p.answer(322, &params(&["#a", "3", "topic"])).is_some());
        p.prune(t0 + Duration::from_secs(40));
        assert_eq!(p.len(), 1, "LUSERS never answered");
        p.prune(t0 + Duration::from_secs(80));
        assert_eq!(p.len(), 0);
    }
}
