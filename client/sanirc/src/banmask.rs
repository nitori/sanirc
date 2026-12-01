//! Ban masks built from a user's nick, user name and host
//! (`docs/client/protocol/isupport-and-modes.md#ban-mask-construction`).

use std::net::IpAddr;

use sanirc_config::BanType;

/// The mask of `ty` for a user. An unknown host gives `nick!*@*` for every
/// type; a user name's `~` (no ident) becomes `*`.
pub fn ban_mask(nick: &str, user: Option<&str>, host: Option<&str>, ty: BanType) -> String {
    let Some(host) = host.filter(|h| !h.is_empty()) else {
        return format!("{nick}!*@*");
    };
    let user = match user.filter(|u| !u.is_empty()) {
        Some(u) => match u.strip_prefix('~') {
            Some(rest) => format!("*{rest}"),
            None => u.to_string(),
        },
        None => "*".into(),
    };
    match ty {
        BanType::Host => format!("*!*@{host}"),
        BanType::Domain => format!("*!*@{}", domain(host)),
        BanType::UserHost => format!("*!{user}@{host}"),
        BanType::UserDomain => format!("*!{user}@{}", domain(host)),
        BanType::Nick => format!("{nick}!*@*"),
    }
}

/// The wider part of a host: an IPv4 address's /24 (`198.51.100.*`), an IPv6
/// address's /64, a name without its first label (`*.isp.example`, which for
/// an address cloak is its /24), a colon-separated cloak without its first
/// segment (`*:b:c:ip`). Anything else (`example.net`, `user/alice`) as it is.
fn domain(host: &str) -> String {
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            let [a, b, c, _] = v4.octets();
            return format!("{a}.{b}.{c}.*");
        }
        Ok(IpAddr::V6(v6)) => {
            let s = v6.segments();
            let net = std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0);
            return format!("{net}/64");
        }
        Err(_) => {}
    }
    if host.contains('.') {
        let labels: Vec<&str> = host.split('.').collect();
        if labels.len() >= 3 {
            return format!("*.{}", labels[1..].join("."));
        }
    } else if let Some((_, rest)) = host.split_once(':')
        && rest.contains(':')
    {
        return format!("*:{rest}");
    }
    host.to_string()
}

/// Every type's mask for a user, without repeats (an unknown host gives one),
/// in [`BanType::ALL`] order.
pub fn all_masks(nick: &str, user: Option<&str>, host: Option<&str>) -> Vec<String> {
    let mut masks: Vec<String> = Vec::new();
    for ty in BanType::ALL {
        let mask = ban_mask(nick, user, host, ty);
        if !masks.contains(&mask) {
            masks.push(mask);
        }
    }
    masks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(user: &str, host: &str) -> Vec<String> {
        BanType::ALL
            .iter()
            .map(|&t| ban_mask("bob", Some(user), Some(host), t))
            .collect()
    }

    #[test]
    fn host_names() {
        assert_eq!(
            all("~bob", "dsl-7.isp.example"),
            [
                "*!*@dsl-7.isp.example",
                "*!*@*.isp.example",
                "*!*bob@dsl-7.isp.example",
                "*!*bob@*.isp.example",
                "bob!*@*",
            ]
        );
        // Two labels, a vhost: the domain is the host.
        assert_eq!(
            ban_mask("bob", Some("b"), Some("example.net"), BanType::Domain),
            "*!*@example.net"
        );
        assert_eq!(
            ban_mask("bob", Some("b"), Some("user/bob"), BanType::UserDomain),
            "*!b@user/bob"
        );
    }

    #[test]
    fn addresses() {
        let d = |host: &str| ban_mask("bob", Some("b"), Some(host), BanType::Domain);
        assert_eq!(d("198.51.100.7"), "*!*@198.51.100.*");
        assert_eq!(d("2001:db8:1:2:aaaa::1"), "*!*@2001:db8:1:2::/64");
        assert_eq!(d("0::1"), "*!*@::/64");
    }

    #[test]
    fn cloaks() {
        let d = |host: &str| ban_mask("bob", Some("b"), Some(host), BanType::Domain);
        // The /24 of an address cloak, the /48 of an IPv6 one.
        assert_eq!(
            d("btz2sqlp.n34eks32.5ecbfek3.ip"),
            "*!*@*.n34eks32.5ecbfek3.ip"
        );
        assert_eq!(
            d("juemlenh:mkrsuaym:2qwxzqks:ip"),
            "*!*@*:mkrsuaym:2qwxzqks:ip"
        );
        assert_eq!(d("bchqdu53.isp.example"), "*!*@*.isp.example");
    }

    #[test]
    fn unknown_host_and_repeats() {
        assert_eq!(ban_mask("bob", None, None, BanType::Host), "bob!*@*");
        assert_eq!(all_masks("bob", None, None), ["bob!*@*"]);
        // Host and domain are the same for a two-label host.
        assert_eq!(
            all_masks("bob", Some("b"), Some("example.net")),
            ["*!*@example.net", "*!b@example.net", "bob!*@*"]
        );
        assert_eq!(
            ban_mask("bob", None, Some("h.example.org"), BanType::UserHost),
            "*!*@h.example.org"
        );
    }
}
