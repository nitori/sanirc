//! The channel mode table: every mode letter, its kind and the rank needed to
//! change it. `CHANMODES` and the parser's view of the modes come from here.

use sanirc_proto::{ChanModes, Prefix};

use crate::rank::{self, MODERATOR, OPERATOR, Rank};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Type A: a list (`b`); without a parameter, the list is shown.
    List,
    /// Type B: always takes a parameter (`k`).
    AlwaysArg,
    /// Type C: takes a parameter only when set (`l`).
    SetArg,
    /// Type D: a flag (`n`, `t`, …).
    Flag,
}

pub struct ModeDef {
    pub letter: u8,
    pub kind: Kind,
    /// The rank needed to change it.
    pub required: Rank,
}

pub const BAN: u8 = b'b';
/// Ban exception: matching users get past bans.
pub const EXCEPT: u8 = b'e';
/// Invite exception: matching users get past `+i`.
pub const INVEX: u8 = b'I';
pub const KEY: u8 = b'k';
pub const LIMIT: u8 = b'l';
pub const INVITE_ONLY: u8 = b'i';
pub const MODERATED: u8 = b'm';
pub const NO_EXTERNAL: u8 = b'n';
pub const SECRET: u8 = b's';
pub const TOPIC_LOCK: u8 = b't';

/// Channel modes other than ranks (those are in [`rank::RANKS`]).
pub const CHANNEL_MODES: &[ModeDef] = &[
    ModeDef {
        letter: BAN,
        kind: Kind::List,
        required: MODERATOR,
    },
    ModeDef {
        letter: EXCEPT,
        kind: Kind::List,
        required: MODERATOR,
    },
    ModeDef {
        letter: INVEX,
        kind: Kind::List,
        required: MODERATOR,
    },
    ModeDef {
        letter: KEY,
        kind: Kind::AlwaysArg,
        required: OPERATOR,
    },
    ModeDef {
        letter: LIMIT,
        kind: Kind::SetArg,
        required: OPERATOR,
    },
    ModeDef {
        letter: INVITE_ONLY,
        kind: Kind::Flag,
        required: OPERATOR,
    },
    ModeDef {
        letter: MODERATED,
        kind: Kind::Flag,
        required: OPERATOR,
    },
    ModeDef {
        letter: NO_EXTERNAL,
        kind: Kind::Flag,
        required: OPERATOR,
    },
    ModeDef {
        letter: SECRET,
        kind: Kind::Flag,
        required: OPERATOR,
    },
    ModeDef {
        letter: TOPIC_LOCK,
        kind: Kind::Flag,
        required: OPERATOR,
    },
];

/// Modes a new channel gets.
pub const DEFAULT_MODES: &[u8] = &[NO_EXTERNAL, TOPIC_LOCK];

/// User modes, as `004` lists them: invisible, operator, server notices,
/// wallops; and `x` (cloaked host) when cloaking is configured.
pub fn user_modes(cloaking: bool) -> &'static str {
    if cloaking { "ioswx" } else { "iosw" }
}

pub fn by_letter(letter: u8) -> Option<&'static ModeDef> {
    CHANNEL_MODES.iter().find(|m| m.letter == letter)
}

fn letters(kind: Kind) -> String {
    CHANNEL_MODES
        .iter()
        .filter(|m| m.kind == kind)
        .map(|m| m.letter as char)
        .collect()
}

/// The `CHANMODES` ISUPPORT value, e.g. `b,k,l,imnst`.
pub fn chanmodes_token() -> String {
    format!(
        "{},{},{},{}",
        letters(Kind::List),
        letters(Kind::AlwaysArg),
        letters(Kind::SetArg),
        letters(Kind::Flag)
    )
}

/// All channel mode letters, ranks included, sorted (for `004`).
pub fn all_letters() -> String {
    let mut all: Vec<u8> = CHANNEL_MODES.iter().map(|m| m.letter).collect();
    all.extend(rank::RANKS.iter().map(|r| r.mode));
    all.sort_unstable();
    all.into_iter().map(char::from).collect()
}

/// Channel mode letters that take a parameter, ranks included, sorted (for `004`).
pub fn param_letters() -> String {
    let mut all: Vec<u8> = CHANNEL_MODES
        .iter()
        .filter(|m| m.kind != Kind::Flag)
        .map(|m| m.letter)
        .collect();
    all.extend(rank::RANKS.iter().map(|r| r.mode));
    all.sort_unstable();
    all.into_iter().map(char::from).collect()
}

/// The tables in the form the shared mode parser takes.
pub fn parser_tables() -> (ChanModes, Prefix) {
    let prefix = Prefix::parse(&rank::prefix_token()).expect("valid PREFIX");
    (ChanModes::parse(&chanmodes_token()), prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert_eq!(chanmodes_token(), "beI,k,l,imnst");
        assert_eq!(all_letters(), "Iabehiklmnoqstv");
        assert_eq!(param_letters(), "Iabehkloqv");
        let (chanmodes, prefix) = parser_tables();
        assert_eq!(chanmodes.kind(b'l'), Some(sanirc_proto::ModeKind::SetArg));
        assert!(prefix.is_prefix_mode(b'h'));
    }
}
