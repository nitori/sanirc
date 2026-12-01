//! Sans-IO IRC client state machine.
//!
//! [`Connection`] never touches sockets, clocks or an async runtime. The caller
//! feeds it received bytes, transport events and the current time, and drains
//! bytes to send, [`Event`]s and the next timer deadline. See
//! `docs/client/decisions/0001-sans-io-protocol-core.md`.

mod command;
mod config;
mod connection;
mod ctcp;
mod decode;
mod echo;
mod event;
mod notify;
mod redact;
mod sasl;
mod state;
mod throttle;

pub use command::{ClientCommand, Typing};
pub use config::{
    ConnectionConfig, NickServConfig, OperConfig, SaslConfig, SaslMechanism, Security,
    ThrottleConfig,
};
pub use connection::Connection;
pub use ctcp::CtcpConfig;
pub use decode::Decoder;
pub use echo::{ECHO_GIVE_UP, ECHO_LATE, request_id};
pub use event::{Event, MessageEvent, MessageKind};
pub use notify::ISON_INTERVAL;
pub use redact::{Redactor, redact};
pub use state::{Channel, Member, State, User};
pub use throttle::Throttle;

pub use sanirc_proto as proto;
