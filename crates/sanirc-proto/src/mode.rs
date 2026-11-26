//! Mode string parsing driven by CHANMODES and PREFIX.

use crate::isupport::{ChanModes, ModeKind, Prefix};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeChange {
    pub set: bool,
    pub mode: u8,
    pub arg: Option<Vec<u8>>,
}

/// Parse a channel mode change, e.g. `+ov-k alice bob key`.
///
/// Prefix modes and list/always-arg modes consume a parameter; set-arg modes only
/// when being set. Unknown modes are assumed to take no parameter. A missing
/// parameter yields `arg: None` (e.g. `MODE #c b` querying the ban list).
pub fn parse_channel_modes(
    modestr: &[u8],
    args: &[Vec<u8>],
    chanmodes: &ChanModes,
    prefix: &Prefix,
) -> Vec<ModeChange> {
    let mut args = args.iter();
    let mut set = true;
    let mut out = Vec::new();
    for &c in modestr {
        match c {
            b'+' => set = true,
            b'-' => set = false,
            _ => {
                let takes_arg = if prefix.is_prefix_mode(c) {
                    true
                } else {
                    match chanmodes.kind(c) {
                        Some(ModeKind::List | ModeKind::AlwaysArg) => true,
                        Some(ModeKind::SetArg) => set,
                        Some(ModeKind::NoArg) | None => false,
                    }
                };
                let arg = if takes_arg {
                    args.next().cloned()
                } else {
                    None
                };
                out.push(ModeChange { set, mode: c, arg });
            }
        }
    }
    out
}

/// Parse a user mode change, e.g. `+iw-x`. User modes take no parameters.
pub fn parse_user_modes(modestr: &[u8]) -> Vec<ModeChange> {
    let mut set = true;
    let mut out = Vec::new();
    for &c in modestr {
        match c {
            b'+' => set = true,
            b'-' => set = false,
            _ => out.push(ModeChange {
                set,
                mode: c,
                arg: None,
            }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mc(set: bool, mode: u8, arg: Option<&str>) -> ModeChange {
        ModeChange {
            set,
            mode,
            arg: arg.map(|a| a.as_bytes().to_vec()),
        }
    }

    #[test]
    fn mixed() {
        let args: Vec<Vec<u8>> = ["alice", "*!*@spam", "secret", "10"]
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect();
        let got = parse_channel_modes(
            b"+obk-l+lm",
            &args,
            &ChanModes::default(),
            &Prefix::default(),
        );
        assert_eq!(
            got,
            vec![
                mc(true, b'o', Some("alice")),
                mc(true, b'b', Some("*!*@spam")),
                mc(true, b'k', Some("secret")),
                mc(false, b'l', None),
                mc(true, b'l', Some("10")),
                mc(true, b'm', None),
            ]
        );
    }

    #[test]
    fn missing_args_and_unknown() {
        let got = parse_channel_modes(b"+bZ", &[], &ChanModes::default(), &Prefix::default());
        assert_eq!(got, vec![mc(true, b'b', None), mc(true, b'Z', None)]);
    }

    #[test]
    fn user_modes() {
        assert_eq!(
            parse_user_modes(b"+i-w"),
            vec![mc(true, b'i', None), mc(false, b'w', None)]
        );
    }
}
