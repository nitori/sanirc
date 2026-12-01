//! What makes a valid nick, channel name or user name, and text truncation.

/// Characters besides letters a nick may start with.
const NICK_SPECIAL: &[u8] = b"[]\\`_^{|}";

/// ASCII only: a letter or special first, then also digits and `-`.
pub fn valid_nick(nick: &str, max_len: usize) -> bool {
    let b = nick.as_bytes();
    let Some((&first, rest)) = b.split_first() else {
        return false;
    };
    b.len() <= max_len
        && (first.is_ascii_alphabetic() || NICK_SPECIAL.contains(&first))
        && rest
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || c == b'-' || NICK_SPECIAL.contains(&c))
}

/// `#` and at least one more character; no space, comma, BEL or control
/// characters.
pub fn valid_channel(name: &str, max_len: usize) -> bool {
    name.len() > 1
        && name.len() <= max_len
        && name.starts_with('#')
        && !name.chars().any(|c| c == ' ' || c == ',' || c.is_control())
}

pub fn is_channel(name: &str) -> bool {
    name.starts_with('#')
}

/// The user name from `USER`, cleaned up: only characters that are safe in a
/// hostmask, at most `max_len` of them, `~` in front (no ident lookup).
pub fn user_name(raw: &str, max_len: usize) -> String {
    let clean: String = raw
        .chars()
        .filter(|&c| c.is_ascii_alphanumeric() || "-_.[]{}\\`^|".contains(c))
        .take(max_len)
        .collect();
    if clean.is_empty() {
        "~user".into()
    } else {
        format!("~{clean}")
    }
}

/// The longest host name used as a host (as `HOSTLEN` elsewhere).
pub const MAX_HOST_LEN: usize = 63;

/// A name from reverse DNS, made usable as a host: lowercase, without the
/// final dot, labels of letters, digits and inner hyphens, at most
/// [`MAX_HOST_LEN`] long. Names that look like addresses (all-digit top
/// label) or reverse zones (`.arpa`) are refused, as is anything else.
pub fn host_name(name: &str) -> Option<String> {
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    let labels: Vec<&str> = name.split('.').collect();
    let label_ok = |l: &&str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let top = labels.last()?;
    let ok = name.len() <= MAX_HOST_LEN
        && labels.iter().all(label_ok)
        && !top.bytes().all(|b| b.is_ascii_digit())
        && *top != "arpa";
    ok.then_some(name)
}

/// `s` cut to at most `max` bytes, on a character boundary.
pub fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nicks() {
        assert!(valid_nick("alice", 30));
        assert!(valid_nick("[a]-1", 30));
        assert!(valid_nick("`_^{|}", 30));
        assert!(!valid_nick("", 30));
        assert!(!valid_nick("1abc", 30));
        assert!(!valid_nick("-abc", 30));
        assert!(!valid_nick("a b", 30));
        assert!(!valid_nick("ä", 30));
        assert!(!valid_nick("a#", 30));
        assert!(!valid_nick("abcd", 3));
    }

    #[test]
    fn channels() {
        assert!(valid_channel("#rust", 50));
        assert!(valid_channel("#ünïcödé", 50));
        assert!(!valid_channel("#", 50));
        assert!(!valid_channel("rust", 50));
        assert!(!valid_channel("#a,b", 50));
        assert!(!valid_channel("#a\x07", 50));
        assert!(!valid_channel("#abc", 3));
    }

    #[test]
    fn users() {
        assert_eq!(user_name("alice", 10), "~alice");
        assert_eq!(user_name("a@b!c d", 10), "~abcd");
        assert_eq!(user_name("verylongusername", 10), "~verylongus");
        assert_eq!(user_name("@@", 10), "~user");
    }

    #[test]
    fn host_names() {
        let ok = |n: &str| host_name(n).unwrap_or_else(|| panic!("{n} refused"));
        assert_eq!(ok("Foo.Example.NET."), "foo.example.net");
        assert_eq!(ok("dsl-1-2-3-4.isp.example"), "dsl-1-2-3-4.isp.example");
        assert_eq!(ok("localhost"), "localhost");
        for bad in [
            "1.2.3.4",
            "1234",
            "4.3.2.1.in-addr.arpa",
            "a..b",
            "-a.example",
            "a-.example",
            "under_score.example",
            "sp ace.example",
            "ä.example",
            "",
            ".",
        ] {
            assert_eq!(host_name(bad), None, "{bad}");
        }
        let long = format!("{}.example", "a".repeat(60));
        assert_eq!(host_name(&long), None);
    }

    #[test]
    fn truncating() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello", 3), "hel");
        assert_eq!(truncate("häh", 2), "h");
        assert_eq!(truncate("häh", 3), "hä");
    }
}
