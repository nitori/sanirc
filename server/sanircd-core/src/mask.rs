//! Masks over `nick!user@host`: wildcards (`*`, `?`) for nicks, user names
//! and host names, and IP ranges in CIDR notation for addresses.
//!
//! Two ways to read the host part:
//!
//! - **Strict** ([`HostMask::parse`], [`Mask::parse_userhost`]), for what
//!   operators write about real addresses: K-lines, `exempt`, `[[oper]]`
//!   hosts. Address masks are normalized, so equal masks are equal text:
//!   `198.51.100.123/24` becomes `198.51.100.0/24`, and the IPv4 wildcards
//!   `198.51.100.*` and `198.51.*` (or `198.51.*.*`) become `/24` and `/16`.
//!   Wildcards that don't cover whole trailing parts (`198.*.100.*`,
//!   `198.51.100.1*`) and wildcards in IPv6 addresses are errors: CIDR says it
//!   better. Host names (`*.example.org`) keep plain wildcards.
//! - **Lenient** ([`HostMask::parse_lenient`], [`Mask::parse_channel`]), for
//!   channel lists (`+b`, `+e`, `+I`): hosts may be cloaked for regular users,
//!   so wildcards anywhere are kept as written. CIDR (`198.51.100.0/24`) is
//!   accepted and normalized too.

use std::fmt;
use std::net::IpAddr;

use sanirc_proto::Casemapping;

use crate::core::CASEMAPPING;

/// A mask that can't be used, and why (shown to whoever wrote it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskError(pub String);

impl fmt::Display for MaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MaskError {}

/// The host part of a mask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostMask {
    /// A host name pattern, e.g. `*.example.org` (or `*`).
    Glob(String),
    /// An address range: the network address (host bits zero) and the
    /// prefix length. A single address has the full length.
    Cidr(IpAddr, u8),
}

impl HostMask {
    /// Read and normalize a host part (see the module docs).
    pub fn parse(text: &str) -> Result<HostMask, MaskError> {
        let err = |what: &str| Err(MaskError(format!("{text:?}: {what}")));
        if text.is_empty() {
            return err("empty host");
        }
        if text.contains([' ', ',', '!', '@']) {
            return err("not a host");
        }
        if let Some((addr, len)) = text.split_once('/') {
            let Ok(ip) = addr.parse::<IpAddr>() else {
                return err("CIDR needs an IP address before the /");
            };
            let max = if ip.is_ipv4() { 32 } else { 128 };
            let Some(len) = len.parse::<u8>().ok().filter(|&l| l <= max) else {
                return err(&format!("the prefix length must be 0 to {max}"));
            };
            return Ok(HostMask::Cidr(network(ip, len), len));
        }
        if text.contains(':') {
            if text.contains(['*', '?']) {
                return err("use CIDR for IPv6 ranges, e.g. 2001:db8::/32");
            }
            return match text.parse::<IpAddr>() {
                Ok(ip) => Ok(HostMask::Cidr(ip, 128)),
                Err(_) => err("not an IPv6 address"),
            };
        }
        if text == "*" {
            return Ok(HostMask::Glob(text.into()));
        }
        // Digits, dots and wildcards only: an IPv4 address or range.
        if text
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '*' | '?'))
        {
            if !text.contains(['*', '?']) {
                return match text.parse::<IpAddr>() {
                    Ok(ip) => Ok(HostMask::Cidr(ip, 32)),
                    Err(_) => err("not an IPv4 address"),
                };
            }
            let bad = || {
                err(
                    "IPv4 wildcards must cover whole trailing parts, e.g. 198.51.100.* or 198.51.*; or use CIDR (198.51.100.0/24)",
                )
            };
            let parts: Vec<&str> = text.split('.').collect();
            if parts.len() > 4 {
                return bad();
            }
            let mut octets = [0u8; 4];
            let mut fixed = 0;
            for (i, part) in parts.iter().enumerate() {
                if *part == "*" {
                    continue;
                }
                // A number after a wildcard part, or a partial wildcard.
                if fixed != i {
                    return bad();
                }
                let Ok(n) = part.parse::<u8>() else {
                    return bad();
                };
                octets[i] = n;
                fixed += 1;
            }
            let len = (fixed * 8) as u8;
            return Ok(HostMask::Cidr(IpAddr::from(octets), len));
        }
        Ok(HostMask::Glob(text.into()))
    }

    /// Read a host part for a channel list: CIDR (normalized) or a single
    /// address if it is one, otherwise a wildcard pattern as written (also
    /// with `/`, as in vhosts like `user/alice`: only an address before the
    /// `/` makes a range).
    pub fn parse_lenient(text: &str) -> Result<HostMask, MaskError> {
        if text.is_empty() || text.contains([' ', ',', '!', '@']) {
            return Err(MaskError(format!("{text:?}: not a host")));
        }
        if let Some((addr, _)) = text.split_once('/')
            && addr.parse::<IpAddr>().is_ok()
        {
            return Self::parse(text);
        }
        match text.parse::<IpAddr>() {
            Ok(ip) => Ok(HostMask::Cidr(ip, full_len(ip) as u8)),
            Err(_) => Ok(HostMask::Glob(text.into())),
        }
    }

    /// Whether `host` (an address or a host name) is in this mask.
    pub fn matches(&self, host: &str) -> bool {
        match self {
            HostMask::Glob(g) => glob(CASEMAPPING, g.as_bytes(), host.as_bytes()),
            HostMask::Cidr(net, len) => host
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_ipv4() == net.is_ipv4() && network(ip, *len) == *net),
        }
    }

    /// Whether everything `other` matches is matched by this one too, as
    /// far as can be told: address ranges inside ranges; host name patterns
    /// only by `*` or the same pattern.
    pub fn covers(&self, other: &HostMask) -> bool {
        match (self, other) {
            (HostMask::Glob(g), _) if g.bytes().all(|b| b == b'*') => true,
            (HostMask::Glob(a), HostMask::Glob(b)) => CASEMAPPING.eq(a.as_bytes(), b.as_bytes()),
            (HostMask::Cidr(net, len), HostMask::Cidr(inner, inner_len)) => {
                net.is_ipv4() == inner.is_ipv4()
                    && len <= inner_len
                    && network(*inner, *len) == *net
            }
            _ => false,
        }
    }

    /// Covers every address (or host).
    pub fn is_everything(&self) -> bool {
        match self {
            HostMask::Glob(g) => g.bytes().all(|b| b == b'*'),
            HostMask::Cidr(_, len) => *len == 0,
        }
    }
}

impl fmt::Display for HostMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostMask::Glob(g) => f.write_str(g),
            HostMask::Cidr(ip, len) if u32::from(*len) == full_len(*ip) => write!(f, "{ip}"),
            HostMask::Cidr(ip, len) => write!(f, "{ip}/{len}"),
        }
    }
}

fn full_len(ip: IpAddr) -> u32 {
    if ip.is_ipv4() { 32 } else { 128 }
}

/// `ip` with everything after the first `len` bits zeroed (a longer `len`
/// than the address has keeps it whole).
pub fn network(ip: IpAddr, len: u8) -> IpAddr {
    let len = u32::from(len).min(full_len(ip));
    match ip {
        IpAddr::V4(v4) => {
            let bits = u32::from(v4);
            let mask = u32::MAX.checked_shl(32 - len).unwrap_or(0);
            IpAddr::from((bits & mask).to_be_bytes())
        }
        IpAddr::V6(v6) => {
            let bits = u128::from(v6);
            let mask = u128::MAX.checked_shl(128 - len).unwrap_or(0);
            IpAddr::from((bits & mask).to_be_bytes())
        }
    }
}

/// A `nick!user@host` mask (bans, K-lines with nick `*`, operator hosts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    pub nick: String,
    pub user: String,
    pub host: HostMask,
}

impl Mask {
    /// A ban mask, completed as by [`normalize`]: `bob` is `bob!*@*`,
    /// `*@host` is `*!*@host`.
    pub fn parse_ban(text: &str) -> Result<Mask, MaskError> {
        let full = normalize(text);
        let (nick, rest) = full.split_once('!').expect("normalized");
        let (user, host) = rest.split_once('@').expect("normalized");
        Self::new(nick, user, host)
    }

    /// A channel list mask (`+b`, `+e`, `+I`), completed like
    /// [`parse_ban`](Self::parse_ban), with a lenient host part.
    pub fn parse_channel(text: &str) -> Result<Mask, MaskError> {
        let full = normalize(text);
        let (nick, rest) = full.split_once('!').expect("normalized");
        let (user, host) = rest.split_once('@').expect("normalized");
        if nick.is_empty() || user.is_empty() || user.contains(['@', '!', ' ']) {
            return Err(MaskError(format!("{full}: not a valid mask")));
        }
        Ok(Mask {
            nick: nick.into(),
            user: user.into(),
            host: HostMask::parse_lenient(host)?,
        })
    }

    /// A `user@host` mask; a bare host is `*@host`.
    pub fn parse_userhost(text: &str) -> Result<Mask, MaskError> {
        if text.contains('!') {
            return Err(MaskError(format!("{text:?}: user@host, without a nick")));
        }
        let (user, host) = text.split_once('@').unwrap_or(("*", text));
        Self::new("*", user, host)
    }

    /// A ban mask kept as plain wildcards, for stored bans from before
    /// masks were checked.
    pub fn glob_ban(text: &str) -> Mask {
        let full = normalize(text);
        let (nick, rest) = full.split_once('!').unwrap_or(("*", &full));
        let (user, host) = rest.split_once('@').unwrap_or(("*", rest));
        Mask {
            nick: nick.into(),
            user: user.into(),
            host: HostMask::Glob(host.into()),
        }
    }

    fn new(nick: &str, user: &str, host: &str) -> Result<Mask, MaskError> {
        if nick.is_empty() || user.is_empty() || user.contains(['@', '!', ' ']) {
            return Err(MaskError(format!("{nick}!{user}@{host}: not a valid mask")));
        }
        Ok(Mask {
            nick: nick.into(),
            user: user.into(),
            host: HostMask::parse(host)?,
        })
    }

    pub fn matches(&self, nick: &str, user: &str, host: &str) -> bool {
        glob(CASEMAPPING, self.nick.as_bytes(), nick.as_bytes())
            && self.matches_userhost(user, host)
    }

    pub fn matches_userhost(&self, user: &str, host: &str) -> bool {
        glob(CASEMAPPING, self.user.as_bytes(), user.as_bytes()) && self.host.matches(host)
    }

    /// Whether it matches a `nick!user@host` prefix.
    pub fn matches_prefix(&self, prefix: &str) -> bool {
        let Some((nick, rest)) = prefix.split_once('!') else {
            return false;
        };
        let Some((user, host)) = rest.split_once('@') else {
            return false;
        };
        self.matches(nick, user, host)
    }

    /// The `user@host` part, as text.
    pub fn userhost(&self) -> String {
        format!("{}@{}", self.user, self.host)
    }
}

impl fmt::Display for Mask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}!{}@{}", self.nick, self.user, self.host)
    }
}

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

    fn host(text: &str) -> String {
        HostMask::parse(text).map_or_else(|e| format!("error: {e}"), |h| h.to_string())
    }

    #[test]
    fn address_masks_are_normalized() {
        // Host bits are dropped; a single address has no prefix.
        assert_eq!(host("198.51.100.123/24"), "198.51.100.0/24");
        assert_eq!(host("198.51.100.7/32"), "198.51.100.7");
        assert_eq!(host("198.51.100.7"), "198.51.100.7");
        assert_eq!(host("2001:db8:1:2:3:4:5:6/48"), "2001:db8:1::/48");
        assert_eq!(host("2001:DB8::1"), "2001:db8::1");
        // IPv4 wildcards over whole trailing parts are CIDR.
        assert_eq!(host("198.51.100.*"), "198.51.100.0/24");
        assert_eq!(host("198.51.*.*"), "198.51.0.0/16");
        assert_eq!(host("198.51.*"), "198.51.0.0/16");
        assert_eq!(host("198.*"), "198.0.0.0/8");
        // Others aren't.
        assert!(host("198.*.100.*").starts_with("error"));
        assert!(host("198.51.100.1*").starts_with("error"));
        assert!(host("198.51.100.?").starts_with("error"));
        assert!(host("2001:db8::*").starts_with("error"));
        assert!(host("198.51.100.0/33").starts_with("error"));
        assert!(host("nonsense/8").starts_with("error"));
        assert!(host("1.2.3").starts_with("error"));
        // Host names keep their wildcards.
        assert_eq!(host("*.example.org"), "*.example.org");
        assert_eq!(host("*"), "*");
    }

    #[test]
    fn address_masks_match() {
        let net = HostMask::parse("198.51.100.0/24").unwrap();
        assert!(net.matches("198.51.100.250"));
        assert!(!net.matches("198.51.101.1"));
        assert!(!net.matches("some.host"));
        let v6 = HostMask::parse("2001:db8::/32").unwrap();
        assert!(v6.matches("2001:db8:ffff::1"));
        assert!(!v6.matches("2001:db9::1"));
        // Ranges only match their own address family.
        assert!(!HostMask::parse("0.0.0.0/0").unwrap().matches("::1"));
        assert!(!HostMask::parse("::1").unwrap().matches("192.0.2.1"));
        assert!(!HostMask::parse("::/0").unwrap().matches("192.0.2.1"));
        assert!(
            HostMask::parse("*.example.org")
                .unwrap()
                .matches("irc.EXAMPLE.org")
        );

        let ban = Mask::parse_ban("*!*@198.51.100.*").unwrap();
        assert_eq!(ban.to_string(), "*!*@198.51.100.0/24");
        assert!(ban.matches_prefix("bob!~b@198.51.100.9"));
        assert!(!ban.matches_prefix("bob!~b@198.51.10.9"));
        assert_eq!(Mask::parse_ban("bob").unwrap().to_string(), "bob!*@*");
        let kline = Mask::parse_userhost("198.51.100.7/24").unwrap();
        assert_eq!(kline.userhost(), "*@198.51.100.0/24");
        assert!(kline.matches_userhost("~x", "198.51.100.200"));
        assert!(Mask::parse_userhost("bob!*@host").is_err());
        assert!(HostMask::parse("*").unwrap().is_everything());
        let covers = |a: &str, b: &str| {
            HostMask::parse(a)
                .unwrap()
                .covers(&HostMask::parse(b).unwrap())
        };
        assert!(covers("127.0.0.1", "127.0.0.1"));
        assert!(covers("10.0.0.0/8", "10.1.2.0/24"));
        assert!(!covers("10.1.2.0/24", "10.0.0.0/8"));
        assert!(!covers("::1", "127.0.0.1"));
        assert!(covers("2001:db8::/32", "2001:db8:1::/48"));
        assert!(covers("*", "*.example.org"));
        assert!(!covers("*.example.org", "irc.example.org"));
        assert!(HostMask::parse("::/0").unwrap().is_everything());
    }

    #[test]
    fn channel_masks_are_lenient() {
        let chan = |t: &str| Mask::parse_channel(t).map(|m| m.to_string());
        assert_eq!(chan("*!*@198.*.100.*").unwrap(), "*!*@198.*.100.*");
        assert_eq!(chan("*@198.51.100.*").unwrap(), "*!*@198.51.100.*");
        assert_eq!(chan("*!*@2001:db8::*").unwrap(), "*!*@2001:db8::*");
        assert_eq!(chan("*!*@198.51.100.7/24").unwrap(), "*!*@198.51.100.0/24");
        assert_eq!(chan("*!*@198.51.100.7").unwrap(), "*!*@198.51.100.7");
        assert!(chan("*!*@1.2.3.0/40").is_err());
        let m = Mask::parse_channel("*!*@*.51.100.*").unwrap();
        assert!(m.matches_prefix("bob!~b@198.51.100.7"));
        assert!(m.matches_prefix("bob!~b@cloak.51.100.x"));
        // Hosts with a `/` that aren't ranges (vhosts).
        assert_eq!(chan("*!*@user/alice").unwrap(), "*!*@user/alice");
        let m = Mask::parse_channel("*!*@user/*").unwrap();
        assert!(m.matches_prefix("bob!~b@user/bob"));
    }

    #[test]
    fn normalizing() {
        assert_eq!(normalize("bob"), "bob!*@*");
        assert_eq!(normalize("*@host"), "*!*@host");
        assert_eq!(normalize("bob!x"), "bob!x@*");
        assert_eq!(normalize("a!b@c"), "a!b@c");
    }
}
