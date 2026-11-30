//! The core's commands. Each declares its minimum parameter count and
//! whether it is allowed before registration; the server answers unknown
//! commands (`421`), missing registration (`451`) and missing parameters
//! (`461`) in one place, so handlers only see well-formed calls. Modules add
//! their own commands to the same table.

mod channel;
mod message;
mod mode;
mod query;
mod registration;

use sanirc_proto::numeric::*;

use crate::caps;
use crate::core::Core;
use crate::server::{Server, SessionId};

pub use registration::{change_nick, try_register};

type Handler = fn(&mut Server, SessionId, &[String]);

/// (name, minimum parameters, allowed before registration, handler)
pub const CORE_COMMANDS: &[(&str, usize, bool, Handler)] = &[
    // Registration and connection.
    ("CAP", 1, true, caps::cap),
    ("NICK", 0, true, registration::nick),
    ("USER", 4, true, registration::user),
    ("PASS", 1, true, registration::pass),
    ("PING", 1, true, registration::ping),
    ("PONG", 0, true, registration::pong),
    ("QUIT", 0, true, registration::quit),
    // Channels.
    ("JOIN", 1, false, channel::join),
    ("PART", 1, false, channel::part),
    ("TOPIC", 1, false, channel::topic),
    ("NAMES", 0, false, channel::names),
    ("LIST", 0, false, channel::list),
    ("INVITE", 2, false, channel::invite),
    ("KICK", 2, false, channel::kick),
    ("MODE", 1, false, mode::mode),
    // Messages.
    ("PRIVMSG", 0, false, message::privmsg),
    ("NOTICE", 0, false, message::notice),
    // Queries.
    ("AWAY", 0, false, query::away),
    ("WHO", 0, false, query::who),
    ("WHOIS", 1, false, query::whois),
    ("ISON", 1, false, query::ison),
    ("USERHOST", 1, false, query::userhost),
    ("MOTD", 0, false, query::motd),
    ("LUSERS", 0, false, query::lusers),
];

pub fn unknown(core: &mut Core, id: SessionId, verb: &str) {
    core.numeric(id, ERR_UNKNOWNCOMMAND, [verb, "Unknown command"]);
}

/// A comma-separated list parameter, empty entries skipped.
fn items(param: &str) -> impl Iterator<Item = &str> {
    param.split(',').filter(|s| !s.is_empty())
}
