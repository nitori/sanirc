//! AWAY, SETNAME, WHO, WHOIS, ISON, USERHOST, MOTD, LUSERS.

use sanirc_proto::numeric::*;

use super::items;
use crate::caps::{AWAY_NOTIFY, MULTI_PREFIX, SETNAME};
use crate::core::key;
use crate::mask;
use crate::modes;
use crate::names::{is_channel, truncate};
use crate::rank::Ranks;
use crate::reply::{MAX_LINE, pack};
use crate::server::{Server, SessionId};
use crate::user::{User, host_of};

pub fn away(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let uid = s.session(id).user;
    let params = match p.first().filter(|t| !t.is_empty()) {
        Some(text) => {
            let text = truncate(text, s.config.limits.away_len).to_string();
            s.user_mut(uid).away = Some(text.clone());
            s.numeric(id, RPL_NOWAWAY, ["You have been marked as being away"]);
            vec![text]
        }
        None => {
            s.user_mut(uid).away = None;
            s.numeric(id, RPL_UNAWAY, ["You are no longer marked as being away"]);
            Vec::new()
        }
    };
    // away-notify: the sender has its 305/306.
    s.notify(uid, Some(id), AWAY_NOTIFY, "AWAY", params);
}

/// `SETNAME :<realname>` (`setname`): everyone with the capability who
/// sees the user, the sender included, is told.
pub fn setname(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let name = &p[0];
    if name.is_empty() || name.len() > s.config.limits.realname_len {
        s.reply(
            id,
            None,
            "FAIL",
            ["SETNAME", "INVALID_REALNAME", "Realname is not valid"],
        );
        return;
    }
    let uid = s.session(id).user;
    s.user_mut(uid).realname = name.clone();
    s.notify(uid, None, SETNAME, "SETNAME", vec![name.clone()]);
}

/// `H` (here) or `G` (gone), plus the channel rank's symbol(s).
fn who_flags(u: &User, ranks: Option<Ranks>, all_prefixes: bool) -> String {
    let mut flags = String::from(if u.away.is_some() { "G" } else { "H" });
    if u.oper.is_some() {
        flags.push('*');
    }
    if let Some(r) = ranks {
        flags.push_str(&r.prefix(all_prefixes));
    }
    flags
}

/// A channel's members, or the users whose nick or `nick!user@host`
/// matches a mask. Invisible users only show up for those sharing a
/// channel with them, or when asked for by their exact nick.
pub fn who(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let Some(mask) = p.first().filter(|m| !m.is_empty()) else {
        s.numeric(id, RPL_ENDOFWHO, ["*", "End of WHO list"]);
        return;
    };
    let uid = s.session(id).user;
    let all_prefixes = s.session(id).caps.has(MULTI_PREFIX);
    let server = s.config.name.clone();
    let row = |chan: &str, u: &User, ranks: Option<Ranks>| {
        [
            chan.to_string(),
            u.user().to_string(),
            u.host.clone(),
            server.clone(),
            u.nick().to_string(),
            who_flags(u, ranks, all_prefixes),
            format!("0 {}", u.realname),
        ]
    };
    let mut rows = Vec::new();
    if is_channel(mask) {
        if let Some(ch) = s.channels.get(&key(mask)) {
            let member = ch.is_member(uid);
            if member || !ch.has(modes::SECRET) {
                for (m, ranks) in &ch.members {
                    let u = &s.users[m];
                    if member || !u.invisible {
                        rows.push(row(&ch.name, u, Some(*ranks)));
                    }
                }
            }
        }
    } else {
        let pattern = if mask == "0" { "*" } else { mask.as_str() };
        let exact = !mask::is_wild(pattern);
        let mut users: Vec<&User> = s.users.values().filter(|u| u.registered).collect();
        users.sort_unstable_by_key(|u| u.id);
        for u in users {
            let hit = if exact {
                key(u.nick()) == key(pattern)
            } else {
                mask::matches(pattern, u.nick()) || mask::matches(pattern, &u.prefix())
            };
            let hidden = !exact && u.invisible && u.id != uid && !s.shares_channel(uid, u.id);
            if hit && !hidden {
                rows.push(row("*", u, None));
            }
        }
    }
    for r in rows {
        s.numeric(id, RPL_WHOREPLY, r);
    }
    s.numeric(id, RPL_ENDOFWHO, [mask.as_str(), "End of WHO list"]);
}

pub fn whois(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let uid = s.session(id).user;
    let all_prefixes = s.session(id).caps.has(MULTI_PREFIX);
    // `WHOIS <server> <nick>` asks a specific server: there is only this one.
    let arg = p.get(1).unwrap_or(&p[0]);
    let nick = items(arg).next().unwrap_or("*").to_string();
    let Some(t) = s.find_nick(&nick) else {
        s.numeric(id, ERR_NOSUCHNICK, [nick.as_str(), "No such nick/channel"]);
        s.numeric(id, RPL_ENDOFWHOIS, [nick.as_str(), "End of /WHOIS list"]);
        return;
    };
    let u = s.user(t);
    let nick = u.nick().to_string();
    let user_row = [
        nick.clone(),
        u.user().to_string(),
        u.host.clone(),
        "*".to_string(),
        u.realname.clone(),
    ];
    let channels: Vec<String> = u
        .channels
        .iter()
        .filter_map(|k| {
            let ch = s.channels.get(k)?;
            if ch.has(modes::SECRET) && !ch.is_member(uid) {
                return None;
            }
            let mut e = ch
                .ranks(t)
                .map(|r| r.prefix(all_prefixes))
                .unwrap_or_default();
            e.push_str(&ch.name);
            Some(e)
        })
        .collect();
    let away = u.away.clone();
    let account = u.account.clone();
    let oper = u.oper.is_some();
    // Pseudo-users have no connection to speak of.
    let secure = !u.sessions.is_empty()
        && u.sessions
            .iter()
            .all(|id| s.sessions.get(id).is_some_and(|session| session.tls));
    // Pseudo-users never idle.
    let idle = if u.pseudo.is_some() {
        0
    } else {
        (s.now.instant - u.last_active).as_secs()
    };
    let idle = idle.to_string();
    let signon = u.signon.to_string();
    // The real host and address: for the user themselves and operators,
    // when `311` doesn't show them already.
    let may_see = t == uid || s.user(uid).oper.is_some();
    let real =
        u.ip.map(host_of)
            .filter(|ip| may_see && (u.host != u.real_host || u.real_host != *ip));
    let real = real.map(|ip| format!("is connecting from *@{} {ip}", u.real_host));
    // Client certificate fingerprints: for the same eyes as the real host.
    let mut certfps: Vec<String> = Vec::new();
    if may_see {
        for fp in u
            .sessions
            .iter()
            .filter_map(|sid| s.sessions.get(sid)?.certfp.clone())
        {
            if !certfps.contains(&fp) {
                certfps.push(fp);
            }
        }
    }
    let server = s.config.name.clone();
    let info = s.config.version.clone();

    s.numeric(id, RPL_WHOISUSER, user_row);
    let overhead = server.len() + s.user(uid).nick().len() + nick.len() + 12;
    for chunk in pack(&channels, MAX_LINE - overhead) {
        s.numeric(id, RPL_WHOISCHANNELS, [nick.as_str(), chunk.as_str()]);
    }
    s.numeric(
        id,
        RPL_WHOISSERVER,
        [nick.as_str(), server.as_str(), info.as_str()],
    );
    if oper {
        s.numeric(id, RPL_WHOISOPERATOR, [nick.as_str(), "is an IRC operator"]);
    }
    if let Some(real) = real {
        s.numeric(id, RPL_WHOISHOST, [nick.as_str(), real.as_str()]);
    }
    if secure {
        s.numeric(
            id,
            RPL_WHOISSECURE,
            [nick.as_str(), "is using a secure connection"],
        );
    }
    for fp in certfps {
        let text = format!("has client certificate fingerprint {fp}");
        s.numeric(id, RPL_WHOISCERTFP, [nick.as_str(), text.as_str()]);
    }
    if let Some(away) = away {
        s.numeric(id, RPL_AWAY, [nick.as_str(), away.as_str()]);
    }
    if let Some(account) = account {
        s.numeric(
            id,
            RPL_WHOISACCOUNT,
            [nick.as_str(), account.as_str(), "is logged in as"],
        );
    }
    s.numeric(
        id,
        RPL_WHOISIDLE,
        [
            nick.as_str(),
            idle.as_str(),
            signon.as_str(),
            "seconds idle, signon time",
        ],
    );
    s.numeric(id, RPL_ENDOFWHOIS, [nick.as_str(), "End of /WHOIS list"]);
}

pub fn ison(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let online: Vec<String> = p
        .iter()
        .flat_map(|a| a.split_whitespace())
        .filter_map(|n| s.find_nick(n))
        .map(|t| s.user(t).nick().to_string())
        .collect();
    s.numeric(id, RPL_ISON, [online.join(" ")]);
}

pub fn userhost(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let replies: Vec<String> = p
        .iter()
        .flat_map(|a| a.split_whitespace())
        .take(5)
        .filter_map(|n| s.find_nick(n))
        .map(|t| {
            let u = s.user(t);
            let here = if u.away.is_some() { '-' } else { '+' };
            format!("{}={here}{}@{}", u.nick(), u.user(), u.host)
        })
        .collect();
    s.numeric(id, RPL_USERHOST, [replies.join(" ")]);
}

pub fn motd(srv: &mut Server, id: SessionId, _p: &[String]) {
    srv.core.motd(id);
}

pub fn lusers(srv: &mut Server, id: SessionId, _p: &[String]) {
    srv.core.lusers(id);
}
