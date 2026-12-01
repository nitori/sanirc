use std::time::Duration;

use jiff::Timestamp;
use sanirc_proto::{Message, ModeChange, Source, Tags};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageKind {
    Privmsg,
    Notice,
    Action,
    /// A CTCP request (PRIVMSG) other than ACTION. `text` holds its parameters.
    Ctcp {
        command: Vec<u8>,
    },
    /// A CTCP reply (NOTICE). `text` holds its parameters.
    CtcpReply {
        command: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageEvent {
    pub kind: MessageKind,
    pub source: Option<Source>,
    pub target: Vec<u8>,
    pub text: Vec<u8>,
    pub tags: Tags,
    /// From the `time` tag (server-time), if present.
    pub time: Option<Timestamp>,
    /// Sent by us (e.g. echoed back by the server).
    pub from_self: bool,
    /// Ours, shown before the server confirmed it (`echo-message`): its
    /// echo, refusal or loss is reported with this id ([`Event::Echo`] and
    /// the following ones).
    pub pending: Option<u64>,
}

/// Everything the connection reports to the application.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Every received line, for the raw log.
    RawIn(Vec<u8>),
    /// Every sent line (without CRLF), with secrets redacted.
    RawOut(Vec<u8>),
    /// Registration finished (end of MOTD).
    Registered {
        nick: Vec<u8>,
    },
    /// The set of enabled capabilities changed.
    Caps {
        enabled: Vec<String>,
    },
    /// SASL authentication succeeded (903 or 907).
    SaslSucceeded,
    /// SASL authentication failed or was impossible. If SASL is required the
    /// connection quits; otherwise registration continues unauthenticated.
    SaslFailed {
        reason: String,
    },
    Message(MessageEvent),
    Joined {
        channel: Vec<u8>,
        source: Source,
        account: Option<Vec<u8>>,
        realname: Option<Vec<u8>>,
        is_self: bool,
    },
    Parted {
        channel: Vec<u8>,
        source: Source,
        reason: Option<Vec<u8>>,
        is_self: bool,
    },
    Kicked {
        channel: Vec<u8>,
        by: Option<Source>,
        target: Vec<u8>,
        reason: Option<Vec<u8>>,
        is_self: bool,
    },
    /// `channels`: the channels the user shared with us, for routing.
    Quit {
        source: Source,
        reason: Option<Vec<u8>>,
        channels: Vec<Vec<u8>>,
    },
    NickChanged {
        old: Vec<u8>,
        new: Vec<u8>,
        is_self: bool,
        channels: Vec<Vec<u8>>,
    },
    /// `changed`: a live TOPIC change rather than the topic sent on join.
    Topic {
        channel: Vec<u8>,
        topic: Vec<u8>,
        by: Option<Vec<u8>>,
        changed: bool,
    },
    TopicWhoTime {
        channel: Vec<u8>,
        setter: Vec<u8>,
        time: Option<Timestamp>,
    },
    Mode {
        target: Vec<u8>,
        source: Option<Source>,
        changes: Vec<ModeChange>,
    },
    /// The member list of a channel is complete (end of NAMES).
    Names {
        channel: Vec<u8>,
    },
    Away {
        source: Source,
        message: Option<Vec<u8>>,
    },
    /// `source` is typing in `target` (a channel, or us): `+typing` in a TAGMSG.
    Typing {
        source: Source,
        target: Vec<u8>,
        state: crate::Typing,
    },
    /// `source` changed its real name (`setname`).
    RealnameChanged {
        source: Source,
        realname: Vec<u8>,
    },
    /// `source` invited `target` (us, or someone else with `invite-notify`)
    /// to `channel`.
    Invited {
        source: Source,
        target: Vec<u8>,
        channel: Vec<u8>,
    },
    Account {
        source: Source,
        account: Option<Vec<u8>>,
    },
    HostChanged {
        source: Source,
        user: Vec<u8>,
        host: Vec<u8>,
    },
    /// Round-trip time of a lag-check PING.
    Lag(Duration),
    /// The server on this plaintext connection demands TLS (STS upgrade
    /// policy). The connection closes right after; reconnect with TLS to
    /// `port` on the same host, never in plaintext.
    StsUpgrade {
        port: u16,
    },
    /// The server on this secure connection advertised an STS persistence
    /// policy: connect to this host only securely for `duration` from now
    /// (refresh on every advertisement, and from the time the connection
    /// closes). Zero removes a stored policy.
    StsPolicy {
        duration: Duration,
    },
    /// Any other server message (numerics, MOTD, errors, …) for display.
    ServerText(Message),
    /// A local problem: invalid command, encoding error, …
    Error(String),
    /// `requested`: we asked to leave (QUIT, SASL required but failed, or an STS
    /// upgrade), so the application should not reconnect automatically as before.
    Disconnected {
        reason: String,
        requested: bool,
        /// The server banned us (`465`), with its reason: don't reconnect
        /// automatically, it would only be refused again.
        banned: Option<String>,
        /// Channels we were in, with their keys if known, for rejoining.
        channels: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    },
    /// The server echoed our pending message `id`: it was delivered, at
    /// `time` (server-time), as `msgid`. The echo's raw line is the
    /// [`Event::RawIn`] before this.
    Echo {
        id: u64,
        time: Option<Timestamp>,
        msgid: Option<String>,
    },
    /// No echo yet [`ECHO_LATE`](crate::ECHO_LATE) after sending `id`.
    EchoLate {
        id: u64,
    },
    /// The server refused `id` (an error answering it, or `ACK` without an
    /// echo): it was not delivered.
    EchoFailed {
        id: u64,
        reason: String,
    },
    /// A nick of the notify list came online (`userhost` if the server said)
    /// or went offline. `initial`: the first state known on this connection
    /// (an offline one is hardly news).
    Notify {
        nick: Vec<u8>,
        userhost: Option<Vec<u8>>,
        online: bool,
        initial: bool,
    },
    /// The replies to request `id` ([`ClientCommand::Request`](crate::ClientCommand::Request))
    /// are complete: its labeled reply, the end of its labeled batch, or an
    /// `ACK` (no reply at all).
    RequestDone {
        id: u64,
    },
    /// Too many CTCP requests came in: none are answered for `pause`.
    CtcpFlood {
        pause: std::time::Duration,
    },
    /// No answer for `id` is coming any more (disconnected, or
    /// [`ECHO_GIVE_UP`](crate::ECHO_GIVE_UP) passed); it may or may not have
    /// been delivered. A very late echo is still reported with [`Event::Echo`].
    EchoAbandoned {
        id: u64,
    },
}
