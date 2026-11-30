//! Wildcard masks (`*`, `?`) over `nick!user@host`, for bans and WHO.

use sanirc_proto::Casemapping;

use crate::server::CASEMAPPING;

/// Whether `subject` matches the glob `mask`, case-insensitively under the
/// server's casemapping. `*` matches any run of bytes, `?` exactly one.
pub fn matches(mask: &str, subject: &str) -> bool {
    glob(CASEMAPPING, mask.as_bytes(), subject.as_bytes())
}

fn glob(cm: Casemapping, mask: &[u8], subject: &[u8]) -> bool {
    let (mut m, mut s) = (0, 0);
    // Where to resume after the last `*`: (mask index after it, subject index).
    let mut star: Option<(usize, usize)> = None;
    while s < subject.len() {
        match mask.get(m) {
            Some(b'*') => {
                star = Some((m + 1, s));
                m += 1;
            }
            Some(&c) if c == b'?' || cm.fold_byte(c) == cm.fold_byte(subject[s]) => {
                m += 1;
                s += 1;
            }
            _ => match star {
                Some((sm, ss)) => {
                    m = sm;
                    s = ss + 1;
                    star = Some((sm, ss + 1));
                }
                None => return false,
            },
        }
    }
    mask[m..].iter().all(|&c| c == b'*')
}

/// A ban mask in full `nick!user@host` form: `bob` → `bob!*@*`,
/// `*@host` → `*!*@host`, `bob!x` → `bob!x@*`.
pub fn normalize(mask: &str) -> String {
    match (mask.find('!'), mask.find('@')) {
        (Some(_), Some(_)) => mask.to_string(),
        (None, Some(_)) => format!("*!{mask}"),
        (Some(_), None) => format!("{mask}@*"),
        (None, None) => format!("{mask}!*@*"),
    }
}

/// Whether the mask has wildcards at all.
pub fn is_wild(mask: &str) -> bool {
    mask.contains(['*', '?'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing() {
        assert!(matches("*", ""));
        assert!(matches("*", "anything"));
        assert!(matches("a?c", "abc"));
        assert!(!matches("a?c", "ac"));
        assert!(matches("*!*@192.0.2.*", "Bob!~b@192.0.2.7"));
        assert!(!matches("*!*@192.0.2.*", "Bob!~b@198.51.100.7"));
        assert!(matches("BOB!*@*", "bob!~b@h"));
        assert!(matches("*a*b*c", "xxaxxbxxbxc"));
        assert!(!matches("*a*b*c", "xxaxxbxxbxcd"));
        assert!(matches("a**", "a"));
        assert!(!matches("", "a"));
    }

    #[test]
    fn normalizing() {
        assert_eq!(normalize("bob"), "bob!*@*");
        assert_eq!(normalize("*@host"), "*!*@host");
        assert_eq!(normalize("bob!x"), "bob!x@*");
        assert_eq!(normalize("a!b@c"), "a!b@c");
    }
}
