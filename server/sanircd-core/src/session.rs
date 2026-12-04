//! One connection: what belongs to the socket rather than the person.

use std::net::IpAddr;
use std::time::Instant;

use crate::caps::CapSet;
use crate::server::{SessionId, UserId};

pub struct Session {
    pub id: SessionId,
    /// The user this connection belongs to. Today one user has one session;
    /// with multi-client a user can have several.
    pub user: UserId,
    pub ip: IpAddr,
    /// Connected over TLS.
    pub tls: bool,
    /// The fingerprint of the client's TLS certificate (CertFP): SHA-256,
    /// lowercase hex.
    pub certfp: Option<String>,
    pub caps: CapSet,
    /// 302 when the client sent `CAP LS 302` (cap values, multi-line LS).
    pub cap_version: u16,
    /// Between `CAP LS`/`REQ` and `CAP END`: registration waits.
    pub cap_negotiating: bool,
    pub connected_at: Instant,
    /// When anything was last received, for the ping timer.
    pub last_recv: Instant,
    /// When the server's PING went out, while unanswered.
    pub ping_sent: Option<Instant>,
    /// An OPER password check is running for this session.
    pub oper_pending: bool,
    /// From an address on the `exempt` list: no per-IP limits, no K-lines.
    pub exempt: bool,
    /// Counted in its address's open connections (under this key).
    pub counted: Option<IpAddr>,
    /// The reverse DNS lookup is running: registration waits.
    pub dns_pending: bool,
}

impl Session {
    pub fn new(id: SessionId, user: UserId, ip: IpAddr, tls: bool, now: Instant) -> Self {
        Self {
            id,
            user,
            ip,
            tls,
            certfp: None,
            caps: CapSet::default(),
            cap_version: 0,
            cap_negotiating: false,
            connected_at: now,
            last_recv: now,
            ping_sent: None,
            oper_pending: false,
            exempt: false,
            counted: None,
            dns_pending: false,
        }
    }
}
