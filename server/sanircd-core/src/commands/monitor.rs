//! MONITOR (IRCv3): a list of nicks whose coming and going the server
//! reports (`730` online, `731` offline). The notifications themselves are
//! sent where nicks appear and disappear (`Core::monitor_notify`).

use sanirc_proto::numeric::*;

use super::items;
use crate::core::{Core, key};
use crate::names::valid_nick;
use crate::reply::{MAX_LINE, pack};
use crate::server::{Server, SessionId, UserId};

pub fn monitor(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let uid = s.session(id).user;
    let targets = p.get(1).map(String::as_str).unwrap_or_default();
    match p[0].as_str() {
        "+" => add(s, id, uid, targets),
        "-" => {
            for target in items(targets) {
                remove(s, uid, target);
            }
        }
        "C" | "c" => {
            for target in s.user(uid).monitoring.clone() {
                remove(s, uid, &target);
            }
        }
        "L" | "l" => {
            let list = s.user(uid).monitoring.clone();
            reply_packed(s, id, RPL_MONLIST, &list);
            s.numeric(id, RPL_ENDOFMONLIST, ["End of MONITOR list"]);
        }
        "S" | "s" => {
            let list = s.user(uid).monitoring.clone();
            status(s, id, &list);
        }
        _ => {}
    }
}

fn add(s: &mut Core, id: SessionId, uid: UserId, targets: &str) {
    let limit = s.config.limits.monitor;
    let nick_len = s.config.limits.nick_len;
    let mut added = Vec::new();
    let mut refused = Vec::new();
    for target in items(targets) {
        if !valid_nick(target, nick_len) {
            continue;
        }
        let k = key(target);
        let u = s.user(uid);
        if u.monitoring.iter().any(|t| key(t) == k) {
            continue;
        }
        if u.monitoring.len() >= limit {
            refused.push(target.to_string());
            continue;
        }
        s.user_mut(uid).monitoring.push(target.to_string());
        s.monitors.entry(k).or_default().insert(uid);
        added.push(target.to_string());
    }
    if !refused.is_empty() {
        let (limit, list) = (limit.to_string(), refused.join(","));
        s.numeric(
            id,
            ERR_MONLISTFULL,
            [limit.as_str(), list.as_str(), "Monitor list is full."],
        );
    }
    status(s, id, &added);
}

fn remove(s: &mut Core, uid: UserId, target: &str) {
    let k = key(target);
    s.user_mut(uid).monitoring.retain(|t| key(t) != k);
    if let Some(watchers) = s.monitors.get_mut(&k) {
        watchers.remove(&uid);
        if watchers.is_empty() {
            s.monitors.remove(&k);
        }
    }
}

/// `730` for those of `targets` online (`nick!user@host`), `731` for the rest.
fn status(s: &mut Core, id: SessionId, targets: &[String]) {
    let mut online = Vec::new();
    let mut offline = Vec::new();
    for target in targets {
        match s.find_nick(target) {
            Some(u) => online.push(s.user(u).prefix()),
            None => offline.push(target.clone()),
        }
    }
    reply_packed(s, id, RPL_MONONLINE, &online);
    reply_packed(s, id, RPL_MONOFFLINE, &offline);
}

/// One numeric per line's worth of comma-separated `items`.
fn reply_packed(s: &mut Core, id: SessionId, numeric: u16, items: &[String]) {
    // ":server 730 nick :" around the list.
    let overhead = s.config.name.len() + s.user_of(id).nick().len() + 12;
    let joined: Vec<String> = pack(items, MAX_LINE - overhead)
        .into_iter()
        .map(|line| line.replace(' ', ","))
        .collect();
    for line in joined {
        s.numeric(id, numeric, [line]);
    }
}
