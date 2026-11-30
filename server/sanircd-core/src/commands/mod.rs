//! The core's commands. Each declares its minimum parameter count and
//! whether it is allowed before registration; the server answers unknown
//! commands (`421`), missing registration (`451`) and missing parameters
//! (`461`) in one place, so handlers only see well-formed calls. Modules add
//! their own commands to the same table.

mod channel;
mod info;
mod kline;
mod message;
mod mode;
mod monitor;
mod oper;
mod query;
mod registration;
mod whowas;

use sanirc_proto::numeric::*;

use crate::caps::{self, CapId, MESSAGE_TAGS, SETNAME};
use crate::core::Core;
use crate::server::{Server, SessionId};

pub use info::help_entry;
pub use kline::banned;
pub use oper::{job_done as core_job_done, start_rehash};
pub use registration::{change_nick, try_register};

type Handler = fn(&mut Server, SessionId, &[String]);

/// (name, minimum parameters, allowed before registration, capability it
/// needs (`421` without), handler)
pub const CORE_COMMANDS: &[(&str, usize, bool, Option<CapId>, Handler)] = &[
    // Registration and connection.
    ("CAP", 1, true, None, caps::cap),
    ("NICK", 0, true, None, registration::nick),
    ("USER", 4, true, None, registration::user),
    ("PASS", 1, true, None, registration::pass),
    ("PING", 1, true, None, registration::ping),
    ("PONG", 0, true, None, registration::pong),
    ("QUIT", 0, true, None, registration::quit),
    // Channels.
    ("JOIN", 1, false, None, channel::join),
    ("PART", 1, false, None, channel::part),
    ("TOPIC", 1, false, None, channel::topic),
    ("NAMES", 0, false, None, channel::names),
    ("LIST", 0, false, None, channel::list),
    ("INVITE", 2, false, None, channel::invite),
    ("KICK", 2, false, None, channel::kick),
    ("KNOCK", 1, false, None, channel::knock),
    ("MODE", 1, false, None, mode::mode),
    // Messages.
    ("PRIVMSG", 0, false, None, message::privmsg),
    ("NOTICE", 0, false, None, message::notice),
    ("TAGMSG", 0, false, Some(MESSAGE_TAGS), message::tagmsg),
    // Queries.
    ("AWAY", 0, false, None, query::away),
    ("SETNAME", 1, false, Some(SETNAME), query::setname),
    ("WHO", 0, false, None, query::who),
    ("WHOIS", 1, false, None, query::whois),
    ("ISON", 1, false, None, query::ison),
    ("USERHOST", 1, false, None, query::userhost),
    ("MOTD", 0, false, None, query::motd),
    ("LUSERS", 0, false, None, query::lusers),
    ("WHOWAS", 1, false, None, whowas::whowas),
    ("MONITOR", 1, false, None, monitor::monitor),
    ("VERSION", 0, false, None, info::version),
    ("TIME", 0, false, None, info::time),
    ("ADMIN", 0, false, None, info::admin),
    ("INFO", 0, false, None, info::info),
    ("HELP", 0, false, None, info::help),
    ("HELPOP", 0, false, None, info::help),
    // Operators.
    ("OPER", 2, false, None, oper::oper),
    ("KILL", 1, false, None, oper::kill),
    ("WALLOPS", 1, false, None, oper::wallops),
    ("REHASH", 0, false, None, oper::rehash),
    ("DIE", 0, false, None, oper::die),
    ("KLINE", 1, false, None, kline::kline),
    ("UNKLINE", 1, false, None, kline::unkline),
    ("STATS", 1, false, None, kline::stats),
];

pub fn unknown(core: &mut Core, id: SessionId, verb: &str) {
    core.numeric(id, ERR_UNKNOWNCOMMAND, [verb, "Unknown command"]);
}

/// A comma-separated list parameter, empty entries skipped.
fn items(param: &str) -> impl Iterator<Item = &str> {
    param.split(',').filter(|s| !s.is_empty())
}
