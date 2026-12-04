//! One IRC network as seen by the UI: how to reach it (`NetworkSpec`), the current
//! sans-IO `Connection` (owned on the UI thread), its buffers, and the channel to
//! the background I/O task. The `Network` outlives individual connections, so
//! buffers survive reconnects.

use std::time::{Duration, Instant};

use async_channel::Sender;
use gpui::{SharedString, Task};
use sanirc_client::{Connection, ConnectionConfig};
use sanirc_config::Server;
use sanirc_net::{ClientCert, NetConfig, TlsMode};
use sanirc_text::passes;

use crate::buffer::{Buffer, BufferKind, Line, LineKind};
use crate::replies::PendingReplies;

/// Target of the raw log buffer. NUL never occurs in IRC names, so this cannot
/// collide with a channel or nick.
pub const RAW_TARGET: &[u8] = b"\0raw";
/// The target of a network's "Server notices" buffer (not a real one either).
pub const SERVER_NOTICES_TARGET: &[u8] = b"\0notices";

/// First reconnect delay; doubles per failed attempt up to `RECONNECT_MAX`.
const RECONNECT_BASE: Duration = Duration::from_secs(5);
const RECONNECT_MAX: Duration = Duration::from_secs(300);

/// Everything needed to (re)connect.
#[derive(Clone, Debug)]
pub struct NetworkSpec {
    /// Name in `networks.toml`; `None` for ad-hoc `/server` connections.
    pub name: Option<String>,
    pub servers: Vec<Server>,
    pub accept_invalid_cert: bool,
    /// Presented when connecting over TLS (`client_cert` in `networks.toml`).
    pub client_cert: Option<ClientCert>,
    pub client: ConnectionConfig,
    pub reconnect: bool,
    /// Write logs and history (`log` in `networks.toml`).
    pub log: bool,
    /// Reopen last session's buffers; `None`: the global setting.
    pub restore_session: Option<bool>,
    /// The name logs and history are filed under, if not `name`.
    pub log_folder: Option<String>,
    /// Commands run once registered, before the auto-join (see
    /// `ConnectionConfig::hold_autojoin`).
    pub connect_commands: Vec<String>,
}

impl NetworkSpec {
    pub fn net_config(&self, server: &Server) -> NetConfig {
        let tls = match (server.tls, self.accept_invalid_cert) {
            (false, _) => TlsMode::Off,
            (true, true) => TlsMode::Insecure,
            (true, false) => TlsMode::Verified,
        };
        let mut cfg = NetConfig::new(server.host.clone(), Some(server.port()), tls);
        cfg.client_cert = self.client_cert.clone();
        cfg
    }
}

/// Enforce an STS policy on a connection about to be made: TLS with certificate
/// verification (no way around it while the policy lasts), and the policy's
/// port if the connection would have been plaintext. Returns whether that
/// changed anything.
pub fn enforce_sts(cfg: &mut NetConfig, policy_port: u16) -> bool {
    let before = (cfg.tls, cfg.port);
    if cfg.tls == TlsMode::Off {
        cfg.port = policy_port;
    }
    cfg.tls = TlsMode::Verified;
    (cfg.tls, cfg.port) != before
}

pub struct Network {
    pub id: u64,
    pub spec: NetworkSpec,
    /// Index into `spec.servers` of the server used (or to use) next.
    pub server_index: usize,
    /// Host of the current server.
    pub host: String,
    /// Port and transport of the current connection (after STS enforcement).
    pub port: u16,
    pub tls: TlsMode,
    /// A host whose server demanded TLS on a plaintext connection, and the port
    /// it named: connections to it use TLS for the rest of the session, even
    /// if the server never stores a persistent policy.
    pub sts_upgrade: Option<(String, u16)>,
    /// The current connection is closing for an STS upgrade; reconnect at once.
    pub upgrading: bool,
    /// The current connection advertised an STS policy; its expiry restarts
    /// when the connection closes.
    pub sts_seen: bool,
    pub conn: Connection,
    /// Identifies the current connection attempt; results of older ones are ignored.
    pub generation: u64,
    /// A transport connect is in flight.
    pub connecting: bool,
    /// Registration completed on the current connection.
    pub registered: bool,
    /// Bytes to the I/O task. `None` until the transport is up.
    pub out: Option<Sender<Vec<u8>>>,
    /// `buffers[0]` is always the server buffer.
    pub buffers: Vec<Buffer>,
    pub timer: Option<Task<()>>,
    pub timer_deadline: Option<Instant>,
    pub lag: Option<Duration>,
    /// Channels the user asked to join; their buffers take focus when joined.
    pub pending_focus: Vec<Vec<u8>>,
    /// Channels to rejoin on the next connection.
    pub rejoin: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    /// Failed attempts since the last successful registration.
    pub attempts: u32,
    pub reconnect: Option<Task<()>>,
    /// Typed commands whose replies are still coming.
    pub replies: PendingReplies,
    /// Typed commands sent as labeled requests (`labeled-response`): request
    /// id → the buffer they were typed in (its target; `None`: not on this
    /// network). Replies carrying the label go there.
    pub requests: std::collections::HashMap<u64, Option<Vec<u8>>>,
    /// The id for the next request.
    pub next_request: u64,
    /// Our `/ping`s waiting for replies: the argument sent and when. Kept a
    /// while, since a ping to a channel gets one reply per member.
    pub pings: Vec<(String, std::time::Instant)>,
    /// Who is typing (`+typing`), by the buffer's folded target.
    pub typing: std::collections::HashMap<Vec<u8>, Vec<Typist>>,
    /// What the notify list knows on this network, by folded nick.
    pub notify: std::collections::HashMap<sanirc_client::proto::IrcKey, NotifyState>,
    /// The received line whose events are being routed (see `router::route`).
    pub last_raw: Option<Vec<u8>>,
    /// Our messages shown before their echo, by echo id: where they go in
    /// the chat log and history once settled (see `router`).
    pub unconfirmed: std::collections::HashMap<u64, Unconfirmed>,
}

/// Someone typing in a buffer.
#[derive(Clone, Debug)]
pub struct Typist {
    pub nick: String,
    /// When it lapses without news.
    pub until: std::time::Instant,
}

/// Replies to a `/ping` count this long after it was sent.
const PING_KEPT: std::time::Duration = std::time::Duration::from_secs(120);

impl Network {
    /// A `/ping` with argument `stamp` was sent at `now`.
    pub fn ping_sent(&mut self, stamp: String, now: std::time::Instant) {
        self.pings
            .retain(|(_, at)| now.duration_since(*at) < PING_KEPT);
        self.pings.push((stamp, now));
    }

    /// A CTCP PING reply with `args`: the round trip, if it answers a
    /// `/ping` of ours.
    pub fn ping_answered(
        &self,
        args: &str,
        now: std::time::Instant,
    ) -> Option<std::time::Duration> {
        self.pings
            .iter()
            .find(|(stamp, at)| stamp == args && now.duration_since(*at) < PING_KEPT)
            .map(|(_, at)| now.duration_since(*at))
    }

    /// Who is typing in the buffer for `target`, still current at `now`.
    pub fn typists(&self, target: &[u8], now: std::time::Instant) -> Vec<&Typist> {
        let key = self.conn.state().casemapping().fold(target);
        self.typing
            .get(&key)
            .map(|list| list.iter().filter(|t| t.until > now).collect())
            .unwrap_or_default()
    }

    /// `nick` stopped typing in `target` (it spoke, or left); everywhere if
    /// `target` is `None`.
    pub fn stop_typing(&mut self, nick: &[u8], target: Option<&[u8]>) {
        let cm = self.conn.state().casemapping();
        let who = cm.fold(nick);
        let matches = |t: &Typist| cm.fold(t.nick.as_bytes()) == who;
        match target {
            Some(target) => {
                if let Some(list) = self.typing.get_mut(&cm.fold(target)) {
                    list.retain(|t| !matches(t));
                }
            }
            None => {
                for list in self.typing.values_mut() {
                    list.retain(|t| !matches(t));
                }
            }
        }
        self.typing.retain(|_, list| !list.is_empty());
    }
}

/// A notify-list nick on one network.
#[derive(Clone, Debug, Default)]
pub struct NotifyState {
    /// As the server last wrote it.
    pub nick: String,
    /// `None`: not known (not connected, or not asked yet).
    pub online: Option<bool>,
    pub userhost: Option<String>,
    pub last_online: Option<jiff::Timestamp>,
    pub last_offline: Option<jiff::Timestamp>,
}

/// A message of ours waiting for its echo, for its log entry.
#[derive(Debug)]
pub struct Unconfirmed {
    /// The conversation it belongs to, and whether it's a private one.
    pub target: Vec<u8>,
    pub query: bool,
    /// The line built locally; replaced by the echo when that comes.
    pub raw: Vec<u8>,
}

impl Network {
    pub fn new(id: u64, spec: NetworkSpec) -> Self {
        let host = spec
            .servers
            .first()
            .map(|s| s.host.clone())
            .unwrap_or_default();
        let title = spec.name.clone().unwrap_or_else(|| host.clone());
        let conn = Connection::new(spec.client.clone(), Instant::now());
        Self {
            id,
            spec,
            server_index: 0,
            host,
            port: 0,
            tls: TlsMode::Off,
            sts_upgrade: None,
            upgrading: false,
            sts_seen: false,
            conn,
            generation: 0,
            connecting: false,
            registered: false,
            out: None,
            buffers: vec![Buffer::new(BufferKind::Server, Vec::new(), title)],
            timer: None,
            timer_deadline: None,
            lag: None,
            pending_focus: Vec::new(),
            rejoin: Vec::new(),
            attempts: 0,
            reconnect: None,
            replies: PendingReplies::default(),
            requests: Default::default(),
            pings: Vec::new(),
            next_request: 1,
            notify: Default::default(),
            typing: Default::default(),
            last_raw: None,
            unconfirmed: Default::default(),
        }
    }

    pub fn label(&self) -> SharedString {
        if let Some(name) = &self.spec.name {
            return name.clone().into();
        }
        self.conn
            .state()
            .isupport
            .network()
            .map(|n| n.to_string())
            .unwrap_or_else(|| self.host.clone())
            .into()
    }

    /// The transport is up and the connection has not closed.
    /// "Become operator" makes sense: online, an operator login saved, and
    /// not an operator yet.
    pub fn can_oper(&self) -> bool {
        self.is_online()
            && self.spec.client.oper.is_some()
            && !self.conn.state().user_modes.contains(&b'o')
    }

    /// "Add certificate to account" makes sense: online over TLS with a
    /// client certificate (whether we are logged in, NickServ tells).
    pub fn can_add_cert(&self) -> bool {
        self.is_online() && self.tls != TlsMode::Off && self.spec.client_cert.is_some()
    }

    pub fn is_online(&self) -> bool {
        self.out.is_some() && !self.conn.is_closed()
    }

    /// The server to try next.
    pub fn server(&self) -> Option<&Server> {
        let n = self.spec.servers.len();
        (n > 0).then(|| &self.spec.servers[self.server_index % n])
    }

    pub fn next_server(&mut self) {
        self.server_index = self.server_index.wrapping_add(1);
    }

    /// The port of this session's STS upgrade for `host`, if there was one.
    pub fn session_sts_port(&self, host: &str) -> Option<u16> {
        self.sts_upgrade
            .as_ref()
            .filter(|(h, _)| h.eq_ignore_ascii_case(host))
            .map(|&(_, port)| port)
    }

    /// Protocol config for the next connection: the configured auto-join list plus
    /// the channels we were in.
    pub fn client_config(&self) -> ConnectionConfig {
        let mut cfg = self.spec.client.clone();
        for (chan, key) in &self.rejoin {
            match cfg
                .autojoin
                .iter_mut()
                .find(|(c, _)| c.eq_ignore_ascii_case(chan))
            {
                Some((_, k)) => {
                    if k.is_none() {
                        k.clone_from(key);
                    }
                }
                None => cfg.autojoin.push((chan.clone(), key.clone())),
            }
        }
        cfg
    }

    pub fn reconnect_delay(&self) -> Duration {
        let factor = 1u32 << self.attempts.min(6);
        (RECONNECT_BASE * factor).min(RECONNECT_MAX)
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        self.conn.decode(bytes).into_owned()
    }

    pub fn same_name(&self, a: &[u8], b: &[u8]) -> bool {
        self.conn.state().casemapping().eq(a, b)
    }

    /// Run the enrichment passes on a new line for buffer `bi`: links everywhere
    /// but the raw log, and channel members' names as nicks.
    pub fn enrich(&self, bi: usize, mut line: Line) -> Line {
        if line.kind == LineKind::Raw {
            return line;
        }
        let st = self.conn.state();
        let body = passes::links(std::mem::take(&mut line.body), st.isupport.chantypes());
        let buf = &self.buffers[bi];
        line.body = match buf.kind {
            BufferKind::Channel => match st.channel(&buf.target) {
                Some(chan) => {
                    passes::nicks(body, |w| chan.members.contains_key(&st.key(w.as_bytes())))
                }
                None => body,
            },
            BufferKind::Query => passes::nicks(body, |w| {
                self.same_name(w.as_bytes(), &buf.target) || st.is_me(w.as_bytes())
            }),
            _ => body,
        };
        line
    }

    /// Index of the buffer for `target`; an empty target is the server buffer.
    pub fn find(&self, target: &[u8]) -> Option<usize> {
        if target.is_empty() {
            return Some(0);
        }
        self.buffers
            .iter()
            .skip(1)
            .position(|b| self.same_name(&b.target, target))
            .map(|i| i + 1)
    }

    /// Find or create a buffer. Order after the server buffer: raw log, channels,
    /// queries; each group sorted by name.
    pub fn buffer_for(&mut self, kind: BufferKind, target: &[u8]) -> usize {
        if let Some(i) = self.find(target) {
            return i;
        }
        let title = match kind {
            BufferKind::Raw => "raw log".to_string(),
            BufferKind::ServerNotices => "server notices".to_string(),
            _ => self.decode(target),
        };
        let cm = self.conn.state().casemapping();
        let rank = |k: BufferKind| match k {
            BufferKind::Raw | BufferKind::ServerNotices => 0,
            BufferKind::Channel => 1,
            _ => 2,
        };
        let key = cm.fold(target);
        let pos = self
            .buffers
            .iter()
            .skip(1)
            .position(|b| (rank(b.kind), cm.fold(&b.target)) > (rank(kind), key.clone()))
            .map_or(self.buffers.len(), |i| i + 1);
        self.buffers
            .insert(pos, Buffer::new(kind, target.to_vec(), title));
        pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sts_upgrades_plaintext_to_policy_port() {
        let mut cfg = NetConfig::new("h", Some(6667), TlsMode::Off);
        assert!(enforce_sts(&mut cfg, 6697));
        assert_eq!((cfg.tls, cfg.port), (TlsMode::Verified, 6697));
    }

    #[test]
    fn sts_keeps_tls_port_but_requires_verification() {
        let mut cfg = NetConfig::new("h", Some(7000), TlsMode::Insecure);
        assert!(enforce_sts(&mut cfg, 6697));
        assert_eq!((cfg.tls, cfg.port), (TlsMode::Verified, 7000));

        let mut cfg = NetConfig::new("h", Some(7000), TlsMode::Verified);
        assert!(!enforce_sts(&mut cfg, 6697));
        assert_eq!(cfg.port, 7000);
    }
}
