//! CAP, NICK, USER, PASS, PING, PONG, QUIT.

use sanirc_proto::numeric::*;

use crate::names::{user_name, valid_nick};
use crate::server::{ClientId, Server, Time, key};

/// No capabilities yet: `LS` and `LIST` are empty and every `REQ` is refused.
/// `LS` and `REQ` hold registration until `CAP END`, as the spec requires.
pub fn cap(s: &mut Server, id: ClientId, p: &[String], now: Time) {
    let sub = p[0].to_ascii_uppercase();
    let nick = s.client(id).nick().to_string();
    let registered = s.client(id).registered;
    match sub.as_str() {
        "LS" => {
            if !registered {
                s.client_mut(id).cap_negotiating = true;
            }
            s.send_to(id, None, "CAP", [nick.as_str(), "LS", ""]);
        }
        "LIST" => s.send_to(id, None, "CAP", [nick.as_str(), "LIST", ""]),
        "REQ" => {
            if !registered {
                s.client_mut(id).cap_negotiating = true;
            }
            let wanted = p.get(1).map_or("", String::as_str);
            s.send_to(id, None, "CAP", [nick.as_str(), "NAK", wanted]);
        }
        "END" => {
            s.client_mut(id).cap_negotiating = false;
            try_register(s, id, now);
        }
        _ => s.numeric(id, ERR_INVALIDCAPCMD, [sub.as_str(), "Invalid CAP command"]),
    }
}

pub fn nick(s: &mut Server, id: ClientId, p: &[String], now: Time) {
    let Some(new) = p.first().filter(|n| !n.is_empty()) else {
        s.numeric(id, ERR_NONICKNAMEGIVEN, ["No nickname given"]);
        return;
    };
    if !valid_nick(new, s.config.limits.nick_len) {
        s.numeric(
            id,
            ERR_ERRONEUSNICKNAME,
            [new.as_str(), "Erroneous nickname"],
        );
        return;
    }
    if s.find_nick(new).is_some_and(|other| other != id) {
        s.numeric(
            id,
            ERR_NICKNAMEINUSE,
            [new.as_str(), "Nickname is already in use"],
        );
        return;
    }
    let client = s.client(id);
    if client.nick.as_deref() == Some(new.as_str()) {
        return;
    }
    let old = client.nick.clone();
    if client.registered {
        let prefix = client.prefix();
        let line = s.line(Some(&prefix), "NICK", [new]);
        s.send_line(id, &line);
        for to in s.neighbours(id) {
            s.send_line(to, &line);
        }
        s.log(format!("{prefix} is now known as {new}"));
    }
    if let Some(old) = old {
        s.nicks.remove(&key(&old));
    }
    s.nicks.insert(key(new), id);
    s.client_mut(id).nick = Some(new.clone());
    try_register(s, id, now);
}

pub fn user(s: &mut Server, id: ClientId, p: &[String], now: Time) {
    if s.client(id).user.is_some() {
        s.numeric(id, ERR_ALREADYREGISTERED, ["You may not reregister"]);
        return;
    }
    let user = user_name(&p[0], s.config.limits.user_len);
    let c = s.client_mut(id);
    c.user = Some(user);
    c.realname = p[3].clone();
    try_register(s, id, now);
}

/// No server passwords yet: accepted and ignored before registration.
pub fn pass(s: &mut Server, id: ClientId, _p: &[String], _now: Time) {
    if s.client(id).registered {
        s.numeric(id, ERR_ALREADYREGISTERED, ["You may not reregister"]);
    }
}

pub fn ping(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let name = s.config.name.clone();
    s.send_to(id, None, "PONG", [name.as_str(), p[0].as_str()]);
}

/// Receiving anything resets the ping timer; nothing more to do.
pub fn pong(_s: &mut Server, _id: ClientId, _p: &[String], _now: Time) {}

pub fn quit(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let reason = match p.first().filter(|r| !r.is_empty()) {
        Some(r) => format!("Quit: {r}"),
        None => "Client Quit".to_string(),
    };
    s.remove_client(id, &reason, Some(&reason));
}

/// Complete registration once NICK and USER are in and CAP negotiation is
/// over.
fn try_register(s: &mut Server, id: ClientId, now: Time) {
    let c = s.client_mut(id);
    if c.registered || c.nick.is_none() || c.user.is_none() || c.cap_negotiating {
        return;
    }
    c.registered = true;
    c.signon = now.unix;
    c.last_active = now.instant;
    let text = format!("{} registered", c.prefix());
    s.log(text);
    s.welcome(id);
}
