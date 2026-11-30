//! PRIVMSG and NOTICE.

use sanirc_proto::numeric::*;

use super::items;
use crate::core::key;
use crate::modes;
use crate::module::HookCall;
use crate::names::is_channel;
use crate::rank::VOICE;
use crate::server::{Server, SessionId};

pub fn privmsg(srv: &mut Server, id: SessionId, p: &[String]) {
    deliver(srv, id, p, "PRIVMSG");
}

pub fn notice(srv: &mut Server, id: SessionId, p: &[String]) {
    deliver(srv, id, p, "NOTICE");
}

/// Send a message to channels and users. A NOTICE never causes an error
/// reply or an away reply (Modern IRC), so that bots can't loop. The
/// sender's own copy goes to its other sessions, and to the sending one with
/// `echo-message`.
fn deliver(srv: &mut Server, id: SessionId, p: &[String], verb: &str) {
    let s = &mut srv.core;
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
    let uid = s.session(id).user;
    let now = s.now.instant;
    s.user_mut(uid).last_active = now;
    let prefix = s.user(uid).prefix();
    let max = s.config.limits.max_targets;
    for (i, target) in items(targets).enumerate() {
        if i >= max {
            if errors {
                s.numeric(id, ERR_TOOMANYTARGETS, [target, "Too many recipients"]);
            }
            continue;
        }
        if is_channel(target) {
            let k = key(target);
            let Some(ch) = s.channels.get(&k) else {
                if errors {
                    s.numeric(id, ERR_NOSUCHNICK, [target, "No such nick/channel"]);
                }
                continue;
            };
            let ranks = ch.ranks(uid);
            let voiced = ranks.is_some_and(|r| r.at_least(VOICE));
            let outside = ranks.is_none() && ch.has(modes::NO_EXTERNAL);
            let muted = !voiced && (ch.has(modes::MODERATED) || ch.is_banned(&prefix));
            let name = ch.name.clone();
            if outside || muted {
                if errors {
                    s.numeric(
                        id,
                        ERR_CANNOTSENDTOCHAN,
                        [name.as_str(), "Cannot send to channel"],
                    );
                }
                continue;
            }
            let event = s.user_event(&prefix, verb, [name.as_str(), text.as_str()]);
            let mut to = s.channel_sessions(&k, Some(uid));
            to.extend(s.echo_sessions(uid, Some(id)));
            s.deliver(&event, to);
        } else {
            let Some(target_id) = s.find_nick(target) else {
                if errors {
                    s.numeric(id, ERR_NOSUCHNICK, [target, "No such nick/channel"]);
                }
                continue;
            };
            let target_user = s.user(target_id);
            let nick = target_user.nick().to_string();
            let away = target_user.away.clone();
            let pseudo = target_user.pseudo;
            let event = s.user_event(&prefix, verb, [nick.as_str(), text.as_str()]);
            let mut to = s.sessions_of([target_id]);
            to.extend(s.echo_sessions(uid, Some(id)));
            to.sort_unstable();
            to.dedup();
            s.deliver(&event, to);
            if let Some(module) = pseudo {
                s.hooks.push_back(HookCall::PseudoMessage {
                    module,
                    from: uid,
                    session: id,
                    to: target_id,
                    text: text.clone(),
                    notice: !errors,
                });
            }
            if errors && let Some(away) = away {
                s.numeric(id, RPL_AWAY, [nick, away]);
            }
        }
    }
}
