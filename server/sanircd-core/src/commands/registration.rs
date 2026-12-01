//! NICK, USER, PASS, PING, PONG, QUIT, and completing registration.
//! (CAP is in `caps.rs`.)

use sanirc_proto::numeric::*;

use crate::core::{Core, key};
use crate::module::HookCall;
use crate::names::{truncate, user_name, valid_nick};
use crate::server::{Server, SessionId, UserId};

pub fn nick(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let Some(new) = p.first().filter(|n| !n.is_empty()) else {
        s.numeric(id, ERR_NONICKNAMEGIVEN, ["No nickname given"]);
        return;
    };
    let uid = s.session(id).user;
    match change_nick(s, uid, new) {
        Ok(_) => try_register(srv, id),
        Err(NickError::InUse) if may_defer(s, id, new) => {
            // Maybe a ghost of this client: decided at registration, once
            // SASL is done (see `try_register`).
            release_nick(s, uid);
            s.user_mut(uid).nick = Some(new.to_string());
        }
        Err(NickError::Erroneous) => {
            s.numeric(
                id,
                ERR_ERRONEUSNICKNAME,
                [new.as_str(), "Erroneous nickname"],
            );
        }
        Err(NickError::InUse) => {
            s.numeric(
                id,
                ERR_NICKNAMEINUSE,
                [new.as_str(), "Nickname is already in use"],
            );
        }
    }
}

/// Whether a taken nick may wait for registration instead of a 433: the
/// session is still negotiating CAP (so it may log in with SASL), and the
/// holder is logged in to an account (so it may be this client's ghost).
fn may_defer(s: &Core, id: SessionId, nick: &str) -> bool {
    let session = s.session(id);
    if !session.cap_negotiating || s.user(session.user).registered {
        return false;
    }
    s.find_nick(nick).is_some_and(|holder| {
        let h = s.user(holder);
        h.registered && h.pseudo.is_none() && h.account.is_some()
    })
}

/// Free the nick a user holds, if the nick table has it for this user (a
/// deferred nick isn't in it).
fn release_nick(s: &mut Core, uid: UserId) {
    if let Some(old) = &s.user(uid).nick
        && s.find_nick(old) == Some(uid)
    {
        s.nicks.remove(&key(old));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NickError {
    Erroneous,
    InUse,
}

/// Give a user a new nick: for NICK, and for modules that force one. Once
/// registered, the change goes to the user's sessions and once to everyone
/// sharing a channel. Whether the nick changed.
pub fn change_nick(s: &mut Core, uid: UserId, new: &str) -> Result<bool, NickError> {
    if !valid_nick(new, s.config.limits.nick_len) {
        return Err(NickError::Erroneous);
    }
    if s.find_nick(new).is_some_and(|other| other != uid) {
        return Err(NickError::InUse);
    }
    let u = s.user(uid);
    if u.nick.as_deref() == Some(new) {
        return Ok(false);
    }
    let old = u.nick.clone();
    let registered = u.registered;
    if registered {
        let prefix = u.prefix();
        s.remember_whowas(uid);
        let event = s.event_from(uid, "NICK", [new]);
        let mut to = s.sessions_of([uid]);
        to.extend(s.sessions_of(s.neighbours(uid)));
        s.deliver(&event, to);
        s.log(format!("{prefix} is now known as {new}"));
        s.hooks.push_back(HookCall::Nick {
            user: uid,
            old: old.clone().unwrap_or_default(),
            new: new.to_string(),
        });
    }
    release_nick(s, uid);
    s.nicks.insert(key(new), uid);
    s.user_mut(uid).nick = Some(new.to_string());
    // MONITOR: the old nick is gone, the new one here (a change of case
    // only is neither).
    if registered
        && let Some(old) = old
        && key(&old) != key(new)
    {
        s.monitor_notify(&old, None);
        let prefix = s.user(uid).prefix();
        s.monitor_notify(new, Some(&prefix));
    }
    Ok(true)
}

pub fn user(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    if s.user_of(id).user.is_some() {
        s.numeric(id, ERR_ALREADYREGISTERED, ["You may not reregister"]);
        return;
    }
    let name = user_name(&p[0], s.config.limits.user_len);
    let realname_len = s.config.limits.realname_len;
    let uid = s.session(id).user;
    let u = s.user_mut(uid);
    u.user = Some(name);
    u.realname = truncate(&p[3], realname_len).to_string();
    try_register(srv, id);
}

/// No server passwords yet: accepted and ignored before registration.
pub fn pass(srv: &mut Server, id: SessionId, _p: &[String]) {
    let s = &mut srv.core;
    if s.user_of(id).registered {
        s.numeric(id, ERR_ALREADYREGISTERED, ["You may not reregister"]);
    }
}

pub fn ping(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let name = s.config.name.clone();
    s.reply(id, None, "PONG", [name.as_str(), p[0].as_str()]);
}

/// Receiving anything resets the ping timer; nothing more to do.
pub fn pong(_srv: &mut Server, _id: SessionId, _p: &[String]) {}

pub fn quit(srv: &mut Server, id: SessionId, p: &[String]) {
    let reason = match p.first().filter(|r| !r.is_empty()) {
        Some(r) => format!("Quit: {r}"),
        None => "Client Quit".to_string(),
    };
    srv.core.remove_session(id, &reason, Some(&reason));
}

/// Complete registration once NICK and USER are in, CAP negotiation is over
/// and the host name lookup is done.
pub fn try_register(srv: &mut Server, id: SessionId) {
    let s = &mut srv.core;
    let Some(session) = s.sessions.get(&id) else {
        return;
    };
    let u = s.user(session.user);
    if session.cap_negotiating
        || session.dns_pending
        || u.registered
        || u.nick.is_none()
        || u.user.is_none()
    {
        return;
    }
    let uid = session.user;
    if !claim_nick(s, id, uid) {
        return;
    }
    // A server ban (K-line), unless the address is exempt.
    if !s.session(id).exempt
        && let Some(reason) = crate::commands::banned(s, uid)
    {
        s.numeric(
            id,
            ERR_YOUREBANNEDCREEP,
            [format!("You are banned from this server: {reason}")],
        );
        let error = format!("K-lined: {reason}");
        s.remove_session(id, "K-lined", Some(&error));
        return;
    }
    s.mark_registered(uid);
    let text = format!("{} registered", s.user(uid).prefix());
    s.log(text);
    s.welcome(id);
    report_modes(s, uid);
    let (nick, prefix) = (s.user(uid).nick().to_string(), s.user(uid).prefix());
    s.monitor_notify(&nick, Some(&prefix));
    s.hooks.push_back(HookCall::Registered { user: uid });
}

/// After the welcome burst: the user modes the connection has had from the
/// start (`MODE alice +ix`), and the cloaked host (`396`). Both only report
/// what applied already.
fn report_modes(s: &mut Core, uid: UserId) {
    let u = s.user(uid);
    let (nick, letters) = (u.nick().to_string(), u.mode_letters());
    let hidden = (u.host != u.real_host).then(|| u.host.clone());
    let to = s.sessions_of([uid]);
    if letters.len() > 1 {
        let event = s.event_from(uid, "MODE", [nick, letters]);
        s.deliver(&event, to.clone());
    }
    if let Some(host) = hidden {
        for session in to {
            s.numeric(
                session,
                RPL_VISIBLEHOST,
                [host.as_str(), "is now your displayed host"],
            );
        }
    }
}

/// Make sure the registering user holds its nick. A nick deferred during
/// CAP negotiation (see `may_defer`) is still held by someone else: a ghost
/// logged in to the same account as this (SASL) client is disconnected and
/// the nick taken over; anyone else keeps it, and this client gets 433 and
/// has to send another NICK. Whether registration can go on.
fn claim_nick(s: &mut Core, id: SessionId, uid: UserId) -> bool {
    let nick = s.user(uid).nick().to_string();
    let Some(holder) = s.find_nick(&nick) else {
        // The holder left in the meantime.
        s.nicks.insert(key(&nick), uid);
        return true;
    };
    if holder == uid {
        return true;
    }
    let (h, u) = (s.user(holder), s.user(uid));
    let ghost = h.registered
        && h.pseudo.is_none()
        && matches!((&h.account, &u.account), (Some(a), Some(b)) if key(a) == key(b));
    if !ghost {
        s.user_mut(uid).nick = None;
        s.numeric(
            id,
            ERR_NICKNAMEINUSE,
            [nick.as_str(), "Nickname is already in use"],
        );
        return false;
    }
    let text = format!("{} replaced by a new connection", h.prefix());
    for session in h.sessions.clone() {
        s.remove_session(session, GHOSTED, Some(GHOSTED));
    }
    s.log(text);
    s.nicks.insert(key(&nick), uid);
    true
}

/// The quit reason of a ghost replaced by a returning client.
const GHOSTED: &str = "Ghosted!";
