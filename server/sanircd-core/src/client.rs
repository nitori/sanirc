//! One connected client.

use std::net::IpAddr;
use std::time::Instant;

use sanirc_proto::IrcKey;

use crate::server::ClientId;

pub struct Client {
    pub id: ClientId,
    pub nick: Option<String>,
    /// The user name with `~` in front, set by `USER`.
    pub user: Option<String>,
    pub realname: String,
    /// The address as text: there are no DNS lookups.
    pub host: String,
    /// Between `CAP LS`/`REQ` and `CAP END`: registration waits.
    pub cap_negotiating: bool,
    pub registered: bool,
    pub away: Option<String>,
    /// User mode `+i`.
    pub invisible: bool,
    /// Channels joined, in join order.
    pub channels: Vec<IrcKey>,
    pub connected_at: Instant,
    /// When anything was last received, for the ping timer.
    pub last_recv: Instant,
    /// When the client last sent a message, for WHOIS idle time.
    pub last_active: Instant,
    /// When the server's PING went out, while unanswered.
    pub ping_sent: Option<Instant>,
    /// Registration time (Unix seconds), for WHOIS.
    pub signon: i64,
}

impl Client {
    pub fn new(id: ClientId, ip: IpAddr, now: Instant) -> Self {
        Self {
            id,
            nick: None,
            user: None,
            realname: String::new(),
            host: host_of(ip),
            cap_negotiating: false,
            registered: false,
            away: None,
            invisible: false,
            channels: Vec::new(),
            connected_at: now,
            last_recv: now,
            last_active: now,
            ping_sent: None,
            signon: 0,
        }
    }

    /// The nick, or `*` before one is set (the target of numerics).
    pub fn nick(&self) -> &str {
        self.nick.as_deref().unwrap_or("*")
    }

    pub fn user(&self) -> &str {
        self.user.as_deref().unwrap_or("~user")
    }

    /// `nick!user@host`, the source of the client's lines.
    pub fn prefix(&self) -> String {
        format!("{}!{}@{}", self.nick(), self.user(), self.host)
    }
}

/// The host shown for an address: IPv4-mapped IPv6 as IPv4, and a `0` in
/// front of IPv6 that would start with `:` (not allowed at the start of a
/// parameter).
fn host_of(ip: IpAddr) -> String {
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
