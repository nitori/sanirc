//! PRIVMSG and NOTICE.

use sanirc_proto::numeric::*;

use super::items;
use crate::modes;
use crate::names::is_channel;
use crate::rank::VOICE;
use crate::server::{ClientId, Server, Time, key};

pub fn privmsg(s: &mut Server, id: ClientId, p: &[String], now: Time) {
    deliver(s, id, p, now, "PRIVMSG");
}

pub fn notice(s: &mut Server, id: ClientId, p: &[String], now: Time) {
    deliver(s, id, p, now, "NOTICE");
}

/// Send a message to channels and users. A NOTICE never causes an error
/// reply or an away reply (Modern IRC), so that bots can't loop.
fn deliver(s: &mut Server, id: ClientId, p: &[String], now: Time, verb: &str) {
    let errors = verb == "PRIVMSG";
    let Some(targets) = p.first().filter(|t| !t.is_empty()) else {
        if errors {
            let text = format!("No recipient given ({verb})");
            s.numeric(id, ERR_NORECIPIENT, [text]);
        }
        return;
    };
    let Some(text) = p.get(1).filter(|t| !t.is_empty()) else {
        if errors {
            s.numeric(id, ERR_NOTEXTTOSEND, ["No text to send"]);
        }
        return;
    };
    s.client_mut(id).last_active = now.instant;
    let prefix = s.client(id).prefix();
    let max = s.config.limits.max_targets;
    for (i, target) in items(targets).enumerate() {
        if i >= max {
            if errors {
                s.numeric(id, ERR_TOOMANYTARGETS, [target, "Too many recipients"]);
            }
            continue;
        }
        if is_channel(target) {
            let Some(ch) = s.channels.get(&key(target)) else {
                if errors {
                    s.numeric(id, ERR_NOSUCHNICK, [target, "No such nick/channel"]);
                }
                continue;
            };
            let ranks = ch.ranks(id);
            let voiced = ranks.is_some_and(|r| r.at_least(VOICE));
            let outside = ranks.is_none() && ch.has(modes::NO_EXTERNAL);
            let muted = !voiced && (ch.has(modes::MODERATED) || ch.is_banned(&prefix));
            let allowed = !outside && !muted;
            let name = ch.name.clone();
            if !allowed {
                if errors {
                    s.numeric(
                        id,
                        ERR_CANNOTSENDTOCHAN,
                        [name.as_str(), "Cannot send to channel"],
                    );
                }
                continue;
            }
            // Recipients with different capabilities will get differently
            // rendered lines (M2); for now everyone gets the same bytes.
            let line = s.line(Some(&prefix), verb, [name.as_str(), text.as_str()]);
            let members: Vec<ClientId> = ch.members.keys().copied().filter(|&m| m != id).collect();
            for m in members {
                s.send_line(m, &line);
            }
        } else {
            let Some(to) = s.find_nick(target) else {
                if errors {
                    s.numeric(id, ERR_NOSUCHNICK, [target, "No such nick/channel"]);
                }
                continue;
            };
            let nick = s.client(to).nick().to_string();
            let line = s.line(Some(&prefix), verb, [nick.as_str(), text.as_str()]);
            s.send_line(to, &line);
            if errors && let Some(away) = s.client(to).away.clone() {
                s.numeric(id, RPL_AWAY, [nick, away]);
            }
        }
    }
}
