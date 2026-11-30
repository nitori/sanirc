//! The command table and dispatch.
//!
//! Each command declares its minimum parameter count and whether it is
//! allowed before registration. Unknown commands (`421`), commands that need
//! registration (`451`) and missing parameters (`461`) are answered here, in
//! one place, so handlers only see well-formed calls.

mod channel;
mod message;
mod mode;
mod query;
mod registration;

use sanirc_proto::numeric::*;
use sanirc_proto::{Command, Message};

use crate::server::{ClientId, Server, Time};

type Handler = fn(&mut Server, ClientId, &[String], Time);

struct CommandDef {
    name: &'static str,
    min_params: usize,
    before_registration: bool,
    handler: Handler,
}

const fn cmd(name: &'static str, min_params: usize, handler: Handler) -> CommandDef {
    CommandDef {
        name,
        min_params,
        before_registration: false,
        handler,
    }
}

const fn pre(name: &'static str, min_params: usize, handler: Handler) -> CommandDef {
    CommandDef {
        name,
        min_params,
        before_registration: true,
        handler,
    }
}

const COMMANDS: &[CommandDef] = &[
    // Registration and connection.
    pre("CAP", 1, registration::cap),
    pre("NICK", 0, registration::nick),
    pre("USER", 4, registration::user),
    pre("PASS", 1, registration::pass),
    pre("PING", 1, registration::ping),
    pre("PONG", 0, registration::pong),
    pre("QUIT", 0, registration::quit),
    // Channels.
    cmd("JOIN", 1, channel::join),
    cmd("PART", 1, channel::part),
    cmd("TOPIC", 1, channel::topic),
    cmd("NAMES", 0, channel::names),
    cmd("LIST", 0, channel::list),
    cmd("INVITE", 2, channel::invite),
    cmd("KICK", 2, channel::kick),
    cmd("MODE", 1, mode::mode),
    // Messages.
    cmd("PRIVMSG", 0, message::privmsg),
    cmd("NOTICE", 0, message::notice),
    // Queries.
    cmd("AWAY", 0, query::away),
    cmd("WHO", 0, query::who),
    cmd("WHOIS", 1, query::whois),
    cmd("ISON", 1, query::ison),
    cmd("USERHOST", 1, query::userhost),
    cmd("MOTD", 0, query::motd),
    cmd("LUSERS", 0, query::lusers),
];

pub fn dispatch(server: &mut Server, id: ClientId, msg: &Message, now: Time) {
    let verb = match &msg.command {
        Command::Verb(v) => v.as_str(),
        Command::Numeric(n) => return unknown(server, id, &format!("{n:03}")),
    };
    let Some(def) = COMMANDS.iter().find(|d| d.name == verb) else {
        return unknown(server, id, verb);
    };
    if !def.before_registration && !server.client(id).registered {
        server.numeric(id, ERR_NOTREGISTERED, ["You have not registered"]);
        return;
    }
    // The driver only passes valid UTF-8 on.
    let params: Vec<String> = msg
        .params
        .iter()
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    if params.len() < def.min_params {
        server.numeric(id, ERR_NEEDMOREPARAMS, [verb, "Not enough parameters"]);
        return;
    }
    (def.handler)(server, id, &params, now);
}

pub fn unknown(server: &mut Server, id: ClientId, verb: &str) {
    server.numeric(id, ERR_UNKNOWNCOMMAND, [verb, "Unknown command"]);
}

/// A comma-separated list parameter, empty entries skipped.
fn items(param: &str) -> impl Iterator<Item = &str> {
    param.split(',').filter(|s| !s.is_empty())
}
