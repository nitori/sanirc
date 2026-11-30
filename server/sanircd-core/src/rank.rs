//! Channel privilege ranks.
//!
//! The rank table is data: adding a rank means adding a row here, which also
//! changes the advertised `PREFIX`. Permission checks compare ranks ("at
//! least moderator") and never look at mode letters.

/// A rank's level. Higher levels can do everything lower ones can.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rank(u8);

pub const VOICE: Rank = Rank(0);
pub const MODERATOR: Rank = Rank(1);
pub const OPERATOR: Rank = Rank(2);
pub const ADMIN: Rank = Rank(3);
pub const OWNER: Rank = Rank(4);

pub struct RankDef {
    pub rank: Rank,
    /// The channel mode that grants it.
    pub mode: u8,
    /// The prefix shown before the nick in NAMES and WHO.
    pub symbol: u8,
    /// The rank needed to grant or take it.
    pub granted_by: Rank,
}

/// Highest rank first, the order `PREFIX` lists them in.
pub const RANKS: &[RankDef] = &[
    RankDef {
        rank: OWNER,
        mode: b'q',
        symbol: b'~',
        granted_by: OWNER,
    },
    RankDef {
        rank: ADMIN,
        mode: b'a',
        symbol: b'&',
        granted_by: OWNER,
    },
    RankDef {
        rank: OPERATOR,
        mode: b'o',
        symbol: b'@',
        granted_by: OPERATOR,
    },
    RankDef {
        rank: MODERATOR,
        mode: b'h',
        symbol: b'%',
        granted_by: OPERATOR,
    },
    RankDef {
        rank: VOICE,
        mode: b'v',
        symbol: b'+',
        granted_by: MODERATOR,
    },
];

pub fn by_mode(mode: u8) -> Option<&'static RankDef> {
    RANKS.iter().find(|r| r.mode == mode)
}

fn def(rank: Rank) -> &'static RankDef {
    RANKS
        .iter()
        .find(|r| r.rank == rank)
        .expect("every rank has a row")
}

/// The `PREFIX` ISUPPORT value, e.g. `(qaohv)~&@%+`.
pub fn prefix_token() -> String {
    let modes: String = RANKS.iter().map(|r| r.mode as char).collect();
    let symbols: String = RANKS.iter().map(|r| r.symbol as char).collect();
    format!("({modes}){symbols}")
}

/// The ranks one member holds (a member can be voiced and moderator at once).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ranks(u8);

impl Ranks {
    pub fn of(rank: Rank) -> Self {
        Self(1 << rank.0)
    }

    pub fn has(self, rank: Rank) -> bool {
        self.0 & (1 << rank.0) != 0
    }

    /// Grant or take a rank; whether anything changed.
    pub fn set(&mut self, rank: Rank, on: bool) -> bool {
        let before = self.0;
        if on {
            self.0 |= 1 << rank.0;
        } else {
            self.0 &= !(1 << rank.0);
        }
        before != self.0
    }

    pub fn highest(self) -> Option<Rank> {
        RANKS.iter().map(|r| r.rank).find(|&r| self.has(r))
    }

    pub fn at_least(self, rank: Rank) -> bool {
        self.highest().is_some_and(|h| h >= rank)
    }

    /// The symbol of the highest rank, for NAMES and WHO.
    pub fn symbol(self) -> Option<char> {
        self.highest().map(|r| def(r).symbol as char)
    }

    /// The symbols of all ranks held, highest first (`multi-prefix`).
    pub fn symbols(self) -> String {
        RANKS
            .iter()
            .filter(|r| self.has(r.rank))
            .map(|r| r.symbol as char)
            .collect()
    }

    /// The mode letters of all ranks held, highest first.
    pub fn modes(self) -> String {
        RANKS
            .iter()
            .filter(|r| self.has(r.rank))
            .map(|r| r.mode as char)
            .collect()
    }

    /// The prefix shown before a nick: all symbols with `multi-prefix`,
    /// else the highest.
    pub fn prefix(self, all: bool) -> String {
        if all {
            self.symbols()
        } else {
            self.symbol().map(String::from).unwrap_or_default()
        }
    }
}

/// Whether a member with `actor` ranks may kick one with `target` ranks.
/// Operators and above kick members up to their own rank (ops kick ops,
/// but not admins or owners); moderators only those ranked below them.
pub fn can_kick(actor: Ranks, target: Ranks) -> bool {
    let target = target.highest();
    match actor.highest() {
        Some(a) if a >= OPERATOR => target.is_none_or(|t| t <= a),
        Some(a) if a >= MODERATOR => target.is_none_or(|t| t < a),
        _ => false,
    }
}

/// Whether `actor` may take a rank away from `target` (beyond holding the
/// rank's `granted_by`): only from members not ranked above them.
pub fn can_demote(actor: Ranks, target: Ranks) -> bool {
    match (actor.highest(), target.highest()) {
        (_, None) => true,
        (Some(a), Some(t)) => t <= a,
        (None, Some(_)) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_and_ranks() {
        assert_eq!(prefix_token(), "(qaohv)~&@%+");
        let mut r = Ranks::of(VOICE);
        assert_eq!(r.symbol(), Some('+'));
        assert!(r.set(MODERATOR, true));
        assert!(!r.set(MODERATOR, true));
        assert_eq!(r.symbol(), Some('%'));
        assert!(r.at_least(VOICE) && r.at_least(MODERATOR) && !r.at_least(OPERATOR));
        assert!(Ranks::default().highest().is_none());
        r.set(OWNER, true);
        assert_eq!(r.symbols(), "~%+");
        assert_eq!(r.modes(), "qhv");
    }

    #[test]
    fn kicking() {
        let owner = Ranks::of(OWNER);
        let admin = Ranks::of(ADMIN);
        let op = Ranks::of(OPERATOR);
        let moderator = Ranks::of(MODERATOR);
        let voice = Ranks::of(VOICE);
        let none = Ranks::default();
        assert!(can_kick(owner, owner) && can_kick(owner, admin));
        assert!(can_kick(admin, admin) && can_kick(admin, op) && !can_kick(admin, owner));
        assert!(can_kick(op, op) && !can_kick(op, admin) && !can_kick(op, owner));
        assert!(can_kick(moderator, voice) && can_kick(moderator, none));
        assert!(!can_kick(moderator, moderator) && !can_kick(moderator, op));
        assert!(!can_kick(voice, none) && !can_kick(none, none));
    }

    #[test]
    fn demoting() {
        let owner = Ranks::of(OWNER);
        let admin = Ranks::of(ADMIN);
        let op = Ranks::of(OPERATOR);
        assert!(can_demote(op, op) && !can_demote(op, admin));
        assert!(can_demote(owner, admin) && !can_demote(admin, owner));
        assert!(can_demote(Ranks::default(), Ranks::default()));
        assert!(!can_demote(Ranks::default(), op));
    }
}
