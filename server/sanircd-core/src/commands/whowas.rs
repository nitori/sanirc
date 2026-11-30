//! WHOWAS: who used a nick recently (kept when users quit or change nick).

use sanirc_proto::numeric::*;

use super::items;
use crate::core::key;
use crate::reply::utc_date;
use crate::server::{Server, SessionId};

/// `WHOWAS <nick>[,nick…] [count]`: the newest entries first, at most
/// `count` per nick (all without one).
pub fn whowas(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let count = p
        .get(1)
        .and_then(|c| c.parse::<usize>().ok())
        .filter(|&c| c > 0)
        .unwrap_or(usize::MAX);
    let server = s.config.name.clone();
    for nick in items(&p[0]) {
        let k = key(nick);
        let rows: Vec<_> = s
            .whowas
            .iter()
            .filter(|e| key(&e.nick) == k)
            .take(count)
            .map(|e| {
                (
                    [
                        e.nick.clone(),
                        e.user.clone(),
                        e.host.clone(),
                        "*".to_string(),
                        e.realname.clone(),
                    ],
                    [e.nick.clone(), server.clone(), utc_date(e.left_at)],
                )
            })
            .collect();
        if rows.is_empty() {
            s.numeric(id, ERR_WASNOSUCHNICK, [nick, "There was no such nickname"]);
        }
        for (user, when) in rows {
            s.numeric(id, RPL_WHOWASUSER, user);
            s.numeric(id, RPL_WHOISSERVER, when);
        }
    }
    s.numeric(id, RPL_ENDOFWHOWAS, [p[0].as_str(), "End of WHOWAS"]);
}
