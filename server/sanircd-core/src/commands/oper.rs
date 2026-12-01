//! Operators: OPER, KILL, WALLOPS, REHASH and DIE. All operators are equal;
//! what they do is announced to the others with server notices (`+s`).

use sanirc_proto::numeric::*;

use crate::core::{Core, CoreJob, JobOwner};
use crate::module::JobResult;
use crate::password;
use crate::server::{Output, Server, SessionId};

/// `481` unless the session's user is an operator.
pub(super) fn require_oper(s: &mut Core, id: SessionId) -> bool {
    if s.user_of(id).oper.is_some() {
        return true;
    }
    s.numeric(
        id,
        ERR_NOPRIVILEGES,
        ["Permission Denied- You're not an IRC operator"],
    );
    false
}

/// `nick (~user@host)` with the real host, and the address if that's a
/// name (`nick (~user@name) [ip]`), for notices to operators.
pub(super) fn who(s: &Core, id: SessionId) -> String {
    let u = s.user_of(id);
    let mut text = format!(
        "{} ({}@{})",
        u.nick(),
        u.user.as_deref().unwrap_or("*"),
        u.real_host
    );
    if let Some(ip) = u.ip.map(crate::user::host_of)
        && ip != u.real_host
    {
        text.push_str(&format!(" [{ip}]"));
    }
    text
}

/// `OPER <name> <password>`: an entry with that name and a host mask
/// matching the user; the password is checked off the core thread.
pub fn oper(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    if s.user_of(id).oper.is_some() {
        s.numeric(id, RPL_YOUREOPER, ["You are now an IRC operator"]);
        return;
    }
    if s.session(id).oper_pending {
        return;
    }
    let name = p[0].clone();
    let u = s.user_of(id);
    let entry = s
        .config
        .opers
        .iter()
        .find(|o| o.name == name && o.hosts.iter().any(|m| u.matches_real(m)));
    let Some(entry) = entry else {
        // Don't tell whether the name or the host was wrong.
        s.numeric(id, ERR_NOOPERHOST, ["No O-lines for your host"]);
        let text = format!(
            "Failed OPER attempt by {} as {name}: no matching entry",
            who(s, id)
        );
        s.server_notice(&text);
        return;
    };
    let (given, stored) = (p[1].clone(), entry.password_hash.clone());
    s.session_mut(id).oper_pending = true;
    s.spawn_job_for(
        JobOwner::Core(CoreJob::Oper { session: id, name }),
        Box::new(move || Box::new(password::verify(&given, &stored)) as JobResult),
    );
}

fn oper_checked(s: &mut Core, id: SessionId, name: String, ok: bool) {
    let Some(session) = s.sessions.get_mut(&id) else {
        return;
    };
    session.oper_pending = false;
    let uid = session.user;
    if !ok {
        s.numeric(id, ERR_PASSWDMISMATCH, ["Password incorrect"]);
        let text = format!(
            "Failed OPER attempt by {} as {name}: wrong password",
            who(s, id)
        );
        s.server_notice(&text);
        return;
    }
    if s.user(uid).oper.is_some() {
        return;
    }
    let u = s.user_mut(uid);
    u.oper = Some(name.clone());
    u.snotices = true;
    let nick = u.nick().to_string();
    s.numeric(id, RPL_YOUREOPER, ["You are now an IRC operator"]);
    for session in s.user(uid).sessions.clone() {
        s.out.push_back(Output::Relax { session });
    }
    let event = s.event_from(uid, "MODE", [nick.as_str(), "+os"]);
    let to = s.sessions_of([uid]);
    s.deliver(&event, to);
    let text = format!("{} is now an operator ({name})", who(s, id));
    s.server_notice(&text);
}

/// `KILL <nick> [:reason]`: disconnect a user.
pub fn kill(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    if !require_oper(s, id) {
        return;
    }
    let Some(target) = s.find_nick(&p[0]) else {
        s.numeric(id, ERR_NOSUCHNICK, [p[0].as_str(), "No such nick/channel"]);
        return;
    };
    if s.user(target).pseudo.is_some() {
        s.numeric(id, ERR_CANTKILLSERVER, ["You can't kill a service"]);
        return;
    }
    let reason = p
        .get(1)
        .filter(|r| !r.is_empty())
        .map_or("No reason given", String::as_str)
        .to_string();
    let killer = s.user_of(id).nick().to_string();
    let victim = s.user(target).nick().to_string();
    let text = format!("Killed ({killer} ({reason}))");
    for session in s.user(target).sessions.clone() {
        s.remove_session(session, &text, Some(&text));
    }
    s.server_notice(&format!("{killer} killed {victim} ({reason})"));
}

/// `WALLOPS :<text>`: to everyone with `+w`.
pub fn wallops(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    if !require_oper(s, id) {
        return;
    }
    let uid = s.session(id).user;
    let mut readers: Vec<_> = s
        .users
        .values()
        .filter(|u| u.wallops)
        .map(|u| u.id)
        .collect();
    readers.sort_unstable();
    let to = s.sessions_of(readers);
    let event = s.event_from(uid, "WALLOPS", [p[0].as_str()]);
    s.deliver(&event, to);
}

/// `REHASH`: read the configuration again (as a job).
pub fn rehash(srv: &mut Server, id: SessionId, _p: &[String]) {
    let s = &mut srv.core;
    if !require_oper(s, id) {
        return;
    }
    if let Some((file, _)) = &s.reloader {
        let file = file.clone();
        s.numeric(id, RPL_REHASHING, [file.as_str(), "Rehashing"]);
    }
    start_rehash(s, Some(id));
}

/// Start reloading the configuration. `by`: the operator's session, `None`
/// for a signal.
pub fn start_rehash(s: &mut Core, by: Option<SessionId>) {
    let Some((_, reloader)) = &s.reloader else {
        s.server_notice("Can't rehash: no configuration file to read");
        return;
    };
    let reloader = reloader.clone();
    s.spawn_job_for(
        JobOwner::Core(CoreJob::Rehash { by }),
        Box::new(move || Box::new(reloader()) as JobResult),
    );
}

fn rehashed(s: &mut Core, by: Option<SessionId>, result: Result<crate::config::Reload, String>) {
    let by = match by.filter(|id| s.sessions.contains_key(id)) {
        Some(id) => s.user_of(id).nick().to_string(),
        None => "the server".into(),
    };
    match result {
        Ok(reload) => {
            s.config.motd = reload.motd;
            s.config.limits = reload.limits;
            s.config.opers = reload.opers;
            s.config.connections = reload.connections;
            s.config.admin = reload.admin;
            let mut text = format!("Configuration reloaded by {by}");
            if !reload.restart_needed.is_empty() {
                text.push_str(&format!(
                    "; these changes need a restart: {}",
                    reload.restart_needed.join(", ")
                ));
            }
            s.server_notice(&text);
        }
        Err(e) => s.server_notice(&format!("Rehash by {by} failed, nothing changed: {e}")),
    }
}

/// `DIE [reason]`: shut the server down.
pub fn die(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    if !require_oper(s, id) {
        return;
    }
    let reason = p
        .first()
        .filter(|r| !r.is_empty())
        .map_or("No reason given", String::as_str)
        .to_string();
    let text = format!("{} is shutting the server down ({reason})", who(s, id));
    s.server_notice(&text);
    s.out.push_back(Output::Shutdown { reason });
}

/// A core job finished.
pub fn job_done(srv: &mut Server, job: CoreJob, result: JobResult) {
    let s = &mut srv.core;
    match job {
        CoreJob::Oper { session, name } => {
            let ok = result.downcast::<bool>().is_ok_and(|ok| *ok);
            oper_checked(s, session, name, ok);
        }
        CoreJob::SaveBan { what } => {
            if let Ok(Err(e)) = result.downcast::<Result<(), String>>().map(|r| *r) {
                s.server_notice(&format!(
                    "Couldn't save {what}: {e}; it only lasts until a restart"
                ));
            }
        }
        CoreJob::Rehash { by } => {
            let result = match result.downcast::<Result<crate::config::Reload, String>>() {
                Ok(r) => *r,
                Err(_) => Err("the reloader returned something else".into()),
            };
            rehashed(s, by, result);
        }
    }
}
