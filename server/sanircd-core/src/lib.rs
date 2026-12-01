//! Sans-IO IRC server core.
//!
//! [`Server`] owns all shared state (users, sessions, nicks, channels) and
//! never touches sockets, clocks or a runtime. The driver feeds it
//! connections, parsed messages (already checked to be valid UTF-8),
//! disconnects, job results and the current time, and carries out its
//! [`Output`]s: lines to send, connections to close, jobs to run.
//!
//! Modules ([`Module`]) add commands, capabilities and pseudo-users, and hook
//! into what happens; services are the first. See `docs/server/design.md`.

mod caps;
mod channel;
pub mod cloak;
mod commands;
mod config;
mod core;
mod label;
mod mask;
mod modes;
mod module;
mod names;
pub mod password;
mod rank;
mod reply;
mod server;
mod session;
mod user;

#[cfg(feature = "testing")]
pub mod testing;

pub use caps::CapSpec;
pub use config::{
    AdminInfo, BanChange, BanStore, ConnectModes, ConnectionLimits, Kline, Limits, OperConfig,
    Reload, Reloader, ServerConfig,
};
pub use core::casefold;
pub use mask::{HostMask, Mask, MaskError};
pub use module::{
    BanInfo, ChannelInfo, ChannelState, CommandSpec, Ctx, Job, JobResult, Module, PseudoUser,
    Refusal, TopicInfo, UserInfo,
};
pub use reply::utc_date;
pub use server::{JobId, Output, Server, SessionId, Time, UserId};

pub use sanirc_proto as proto;
