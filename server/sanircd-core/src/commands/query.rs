//! AWAY, WHO, WHOIS, ISON, USERHOST, MOTD, LUSERS.

use sanirc_proto::numeric::*;

use super::items;
use crate::client::Client;
use crate::mask;
use crate::modes;
use crate::names::{is_channel, truncate};
use crate::rank::Ranks;
use crate::reply::{MAX_LINE, pack};
use crate::server::{ClientId, Server, Time, key};

pub fn away(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    match p.first().filter(|t| !t.is_empty()) {
        Some(text) => {
            let text = truncate(text, s.config.limits.away_len).to_string();
            s.client_mut(id).away = Some(text);
            s.numeric(id, RPL_NOWAWAY, ["You have been marked as being away"]);
        }
        None => {
            s.client_mut(id).away = None;
            s.numeric(id, RPL_UNAWAY, ["You are no longer marked as being away"]);
        }
    }
}

/// `H` (here) or `G` (gone), plus the highest channel rank's symbol.
fn who_flags(c: &Client, ranks: Option<Ranks>) -> String {
    let mut flags = String::from(if c.away.is_some() { "G" } else { "H" });
    flags.extend(ranks.and_then(Ranks::symbol));
    flags
}

/// A channel's members, or the users whose nick or `nick!user@host`
/// matches a mask. Invisible users only show up for those sharing a
/// channel with them, or when asked for by their exact nick.
pub fn who(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let Some(mask) = p.first().filter(|m| !m.is_empty()) else {
        s.numeric(id, RPL_ENDOFWHO, ["*", "End of WHO list"]);
        return;
    };
    let server = s.config.name.clone();
    let row = |chan: &str, c: &Client, ranks: Option<Ranks>| {
        [
            chan.to_string(),
            c.user().to_string(),
            c.host.clone(),
            server.clone(),
            c.nick().to_string(),
            who_flags(c, ranks),
            format!("0 {}", c.realname),
        ]
    };
    let mut rows = Vec::new();
    if is_channel(mask) {
        if let Some(ch) = s.channels.get(&key(mask)) {
            let member = ch.is_member(id);
            if member || !ch.has(modes::SECRET) {
                for (m, ranks) in &ch.members {
                    let c = &s.clients[m];
                    if member || !c.invisible {
                        rows.push(row(&ch.name, c, Some(*ranks)));
                    }
                }
            }
        }
    } else {
        let pattern = if mask == "0" { "*" } else { mask.as_str() };
        let exact = !mask::is_wild(pattern);
        for c in s.clients.values().filter(|c| c.registered) {
            let hit = if exact {
                key(c.nick()) == key(pattern)
            } else {
                mask::matches(pattern, c.nick()) || mask::matches(pattern, &c.prefix())
            };
            let hidden = !exact && c.invisible && c.id != id && !s.shares_channel(id, c.id);
            if hit && !hidden {
                rows.push(row("*", c, None));
            }
        }
    }
    for r in rows {
        s.numeric(id, RPL_WHOREPLY, r);
    }
    s.numeric(id, RPL_ENDOFWHO, [mask.as_str(), "End of WHO list"]);
}

pub fn whois(s: &mut Server, id: ClientId, p: &[String], now: Time) {
    // `WHOIS <server> <nick>` asks a specific server: there is only this one.
    let arg = p.get(1).unwrap_or(&p[0]);
    let nick = items(arg).next().unwrap_or("*").to_string();
    let Some(t) = s.find_nick(&nick) else {
        s.numeric(id, ERR_NOSUCHNICK, [nick.as_str(), "No such nick/channel"]);
        s.numeric(id, RPL_ENDOFWHOIS, [nick.as_str(), "End of /WHOIS list"]);
        return;
    };
    let c = s.client(t);
    let nick = c.nick().to_string();
    let user_row = [
        nick.clone(),
        c.user().to_string(),
        c.host.clone(),
        "*".to_string(),
        c.realname.clone(),
    ];
    let channels: Vec<String> = c
        .channels
        .iter()
        .filter_map(|k| {
            let ch = s.channels.get(k)?;
            if ch.has(modes::SECRET) && !ch.is_member(id) {
                return None;
            }
            let mut e = String::new();
            e.extend(ch.ranks(t).and_then(Ranks::symbol));
            e.push_str(&ch.name);
            Some(e)
        })
        .collect();
    let away = c.away.clone();
    let idle = (now.instant - c.last_active).as_secs().to_string();
    let signon = c.signon.to_string();
    let server = s.config.name.clone();
    let info = s.config.version.clone();

    s.numeric(id, RPL_WHOISUSER, user_row);
    let overhead = server.len() + s.client(id).nick().len() + nick.len() + 12;
    for chunk in pack(&channels, MAX_LINE - overhead) {
        s.numeric(id, RPL_WHOISCHANNELS, [nick.as_str(), chunk.as_str()]);
    }
    s.numeric(
        id,
        RPL_WHOISSERVER,
        [nick.as_str(), server.as_str(), info.as_str()],
    );
    if let Some(away) = away {
        s.numeric(id, RPL_AWAY, [nick.as_str(), away.as_str()]);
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

pub fn ison(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let online: Vec<String> = p
        .iter()
        .flat_map(|a| a.split_whitespace())
        .filter_map(|n| s.find_nick(n))
        .map(|t| s.client(t).nick().to_string())
        .collect();
    s.numeric(id, RPL_ISON, [online.join(" ")]);
}

pub fn userhost(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let replies: Vec<String> = p
        .iter()
        .flat_map(|a| a.split_whitespace())
        .take(5)
        .filter_map(|n| s.find_nick(n))
        .map(|t| {
            let c = s.client(t);
            let here = if c.away.is_some() { '-' } else { '+' };
            format!("{}={here}{}@{}", c.nick(), c.user(), c.host)
        })
        .collect();
    s.numeric(id, RPL_USERHOST, [replies.join(" ")]);
}

pub fn motd(s: &mut Server, id: ClientId, _p: &[String], _now: Time) {
    s.motd(id);
}

pub fn lusers(s: &mut Server, id: ClientId, _p: &[String], _now: Time) {
    s.lusers(id);
}
