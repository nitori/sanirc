//! Sans-IO IRC server core.
//!
//! [`Server`] owns all shared state (clients, nicks, channels) and never touches
//! sockets, clocks or a runtime. The driver feeds it connections, parsed messages
//! (already checked to be valid UTF-8), disconnects and the current time, and
//! carries out its [`Output`]s: lines to send, connections to close. See
//! `docs/server/design.md`.

mod channel;
mod client;
mod commands;
mod config;
mod mask;
mod modes;
mod names;
mod rank;
mod reply;
mod server;

pub use config::{Limits, ServerConfig};
pub use server::{ClientId, Output, Server, Time};

pub use sanirc_proto as proto;
