//! JOIN, PART, TOPIC, NAMES, LIST, INVITE, KICK.

use sanirc_proto::IrcKey;
use sanirc_proto::numeric::*;

use super::items;
use crate::caps::{AWAY_NOTIFY, INVITE_NOTIFY};
use crate::channel::{Channel, Topic};
use crate::core::{Core, key};
use crate::modes;
use crate::module::HookCall;
use crate::names::{is_channel, truncate, valid_channel};
use crate::rank::{self, MODERATOR, OPERATOR, Ranks};
use crate::server::{Server, SessionId, UserId};

pub fn join(srv: &mut Server, id: SessionId, p: &[String]) {
    let uid = srv.core.session(id).user;
    if p[0] == "0" {
        let chans = srv.core.user(uid).channels.clone();
        for k in chans {
            let name = srv.core.channels[&k].name.clone();
            part_one(&mut srv.core, id, uid, &name, None);
        }
        return;
    }
    let mut keys = p.get(1).map(|k| k.split(',')).into_iter().flatten();
    for name in items(&p[0]) {
        let given = keys.next().filter(|k| !k.is_empty());
        join_one(srv, id, uid, name, given);
    }
}

fn join_one(srv: &mut Server, id: SessionId, uid: UserId, name: &str, given_key: Option<&str>) {
    let s = &mut srv.core;
    if !is_channel(name) {
        s.numeric(id, ERR_NOSUCHCHANNEL, [name, "No such channel"]);
        return;
    }
    if !valid_channel(name, s.config.limits.channel_len) {
        s.numeric(id, ERR_BADCHANMASK, [name, "Bad Channel Mask"]);
        return;
    }
    let k = key(name);
    let user = s.user(uid);
    if user.channels.contains(&k) {
        return;
    }
    if user.channels.len() >= s.config.limits.channels_per_client {
        s.numeric(
            id,
            ERR_TOOMANYCHANNELS,
            [name, "You have joined too many channels"],
        );
        return;
    }

    // A new channel: a module (ChanServ) may know it as registered and give
    // its saved topic, modes and bans, which apply to this first joiner too.
    let created = !s.channels.contains_key(&k);
    if created {
        let template = srv.channel_template(name);
        let s = &mut srv.core;
        let mut ch = Channel::new(name.to_string(), s.now.unix());
        if let Some(state) = template {
            ch.restore(state);
            ch.registered = true;
        }
        s.channels.insert(k.clone(), ch);
    }

    let s = &mut srv.core;
    let masks = s.user(uid).ban_prefixes();
    let ch = &s.channels[&k];
    let invited = ch.invites.contains(&uid) || ch.invite_exempt(&masks);
    let refusal = if ch.is_banned(&masks) {
        Some((ERR_BANNEDFROMCHAN, "Cannot join channel (+b)"))
    } else if ch.has(modes::INVITE_ONLY) && !invited {
        Some((ERR_INVITEONLYCHAN, "Cannot join channel (+i)"))
    } else if ch.key.as_deref().is_some_and(|k| given_key != Some(k)) {
        Some((ERR_BADCHANNELKEY, "Cannot join channel (+k)"))
    } else if ch.limit.is_some_and(|l| ch.members.len() >= l) {
        Some((ERR_CHANNELISFULL, "Cannot join channel (+l)"))
    } else {
        None
    };
    let shown = ch.name.clone();
    let refusal = match refusal {
        Some((numeric, text)) => Some((numeric, text.to_string())),
        None => srv.can_join(uid, name).err().map(|r| (r.numeric, r.text)),
    };
    if let Some((numeric, text)) = refusal {
        let s = &mut srv.core;
        // Don't leave behind a channel nobody got into.
        if created {
            s.channels.remove(&k);
        }
        s.numeric(id, numeric, [shown.as_str(), text.as_str()]);
        return;
    }

    let s = &mut srv.core;
    let ch = s.channels.get_mut(&k).expect("exists");
    ch.invites.remove(&uid);
    // Whoever creates an unregistered channel runs it; in a registered one,
    // ranks come from the module (the access list).
    let ranks = if created && !ch.registered {
        Ranks::of(OPERATOR)
    } else {
        Ranks::default()
    };
    ch.members.insert(uid, ranks);
    s.user_mut(uid).channels.push(k.clone());

    let name = s.channels[&k].name.clone();
    let event = s.join_event(uid, &name);
    let to = s.channel_sessions(&k, None);
    s.deliver(&event, to);
    // away-notify: someone who is away arrives away.
    if let Some(away) = s.user(uid).away.clone() {
        let to = s.with_cap(s.channel_sessions(&k, Some(uid)), AWAY_NOTIFY);
        if !to.is_empty() {
            let event = s.event_from(uid, "AWAY", [away]);
            s.deliver(&event, to);
        }
    }
    send_topic(s, id, &k, false);
    s.names(id, &name);
    s.hooks.push_back(HookCall::Join {
        user: uid,
        channel: name,
        created,
    });
}

/// `332` + `333`, or with `always` also `331` when there is no topic.
fn send_topic(s: &mut Core, id: SessionId, k: &IrcKey, always: bool) {
    let ch = &s.channels[k];
    let name = ch.name.clone();
    match &ch.topic {
        Some(t) => {
            let (text, setter, at) = (t.text.clone(), t.setter.clone(), t.set_at.to_string());
            s.numeric(id, RPL_TOPIC, [name.as_str(), text.as_str()]);
            s.numeric(id, RPL_TOPICWHOTIME, [name, setter, at]);
        }
        None if always => s.numeric(id, RPL_NOTOPIC, [name.as_str(), "No topic is set"]),
        None => {}
    }
}

pub fn part(srv: &mut Server, id: SessionId, p: &[String]) {
    let uid = srv.core.session(id).user;
    let reason = p.get(1).filter(|r| !r.is_empty()).cloned();
    for name in items(&p[0]) {
        part_one(&mut srv.core, id, uid, name, reason.as_deref());
    }
}

fn part_one(s: &mut Core, id: SessionId, uid: UserId, name: &str, reason: Option<&str>) {
    let k = key(name);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [name, "No such channel"]);
        return;
    };
    if !ch.is_member(uid) {
        let name = ch.name.clone();
        s.numeric(
            id,
            ERR_NOTONCHANNEL,
            [name.as_str(), "You're not on that channel"],
        );
        return;
    }
    let mut params = vec![ch.name.clone()];
    params.extend(reason.map(String::from));
    let event = s.event_from(uid, "PART", params);
    let to = s.channel_sessions(&k, None);
    s.deliver(&event, to);
    s.leave_channel(uid, &k);
}

pub fn topic(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let uid = s.session(id).user;
    let k = key(&p[0]);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [p[0].as_str(), "No such channel"]);
        return;
    };
    let name = ch.name.clone();
    let ranks = ch.ranks(uid);
    let Some(text) = p.get(1) else {
        if ranks.is_none() && ch.has(modes::SECRET) {
            s.numeric(
                id,
                ERR_NOTONCHANNEL,
                [name.as_str(), "You're not on that channel"],
            );
        } else {
            send_topic(s, id, &k, true);
        }
        return;
    };
    // Operators may set any topic (override), which is announced.
    let oper = s.user(uid).oper.is_some();
    let overridden = match ranks {
        None if oper => true,
        None => {
            s.numeric(
                id,
                ERR_NOTONCHANNEL,
                [name.as_str(), "You're not on that channel"],
            );
            return;
        }
        Some(ranks) if ch.has(modes::TOPIC_LOCK) && !ranks.at_least(MODERATOR) => {
            if !oper {
                s.numeric(
                    id,
                    ERR_CHANOPRIVSNEEDED,
                    [name.as_str(), "You're not channel operator"],
                );
                return;
            }
            true
        }
        Some(_) => false,
    };
    if overridden {
        let nick = s.user(uid).nick().to_string();
        s.server_notice(&format!("{nick} used operator override on {name}: TOPIC"));
    }
    let text = truncate(text, s.config.limits.topic_len).to_string();
    let prefix = s.user(uid).prefix();
    let event = s.event_from(uid, "TOPIC", [name.as_str(), text.as_str()]);
    let set_at = s.now.unix();
    let ch = s.channels.get_mut(&k).expect("checked above");
    ch.topic = (!text.is_empty()).then_some(Topic {
        text,
        setter: prefix,
        set_at,
    });
    if ch.registered {
        s.hooks
            .push_back(HookCall::ChannelChanged { channel: name });
    }
    let to = s.channel_sessions(&k, None);
    s.deliver(&event, to);
}

pub fn names(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let Some(arg) = p.first() else {
        s.numeric(id, RPL_ENDOFNAMES, ["*", "End of /NAMES list"]);
        return;
    };
    for name in items(arg) {
        s.names(id, name);
    }
}

pub fn list(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let uid = s.session(id).user;
    let wanted: Option<Vec<_>> = p.first().map(|a| items(a).map(key).collect());
    let rows: Vec<[String; 3]> = s
        .channels
        .iter()
        .filter(|(k, _)| wanted.as_ref().is_none_or(|w| w.contains(k)))
        .filter(|(_, ch)| !ch.has(modes::SECRET) || ch.is_member(uid))
        .map(|(_, ch)| {
            let topic = ch.topic.as_ref().map_or("", |t| t.text.as_str());
            [
                ch.name.clone(),
                ch.members.len().to_string(),
                topic.to_string(),
            ]
        })
        .collect();
    s.numeric(id, RPL_LISTSTART, ["Channel", "Users  Name"]);
    for row in rows {
        s.numeric(id, RPL_LIST, row);
    }
    s.numeric(id, RPL_LISTEND, ["End of /LIST"]);
}

pub fn invite(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let uid = s.session(id).user;
    let (nick, chan) = (p[0].as_str(), p[1].as_str());
    let Some(target) = s.find_nick(nick) else {
        s.numeric(id, ERR_NOSUCHNICK, [nick, "No such nick/channel"]);
        return;
    };
    let k = key(chan);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [chan, "No such channel"]);
        return;
    };
    let name = ch.name.clone();
    // Operators may invite anywhere (override), which is announced.
    let oper = s.user(uid).oper.is_some();
    let member = ch.ranks(uid);
    let ranks = match member {
        Some(r) => r,
        None if oper => Ranks::default(),
        None => {
            s.numeric(
                id,
                ERR_NOTONCHANNEL,
                [name.as_str(), "You're not on that channel"],
            );
            return;
        }
    };
    let mut overridden = member.is_none();
    let target_nick = s.user(target).nick().to_string();
    if ch.is_member(target) {
        s.numeric(
            id,
            ERR_USERONCHANNEL,
            [target_nick.as_str(), name.as_str(), "is already on channel"],
        );
        return;
    }
    if ch.has(modes::INVITE_ONLY) && !ranks.at_least(MODERATOR) {
        if !oper {
            s.numeric(
                id,
                ERR_CHANOPRIVSNEEDED,
                [name.as_str(), "You're not channel operator"],
            );
            return;
        }
        overridden = true;
    }
    if overridden {
        let nick = s.user(uid).nick().to_string();
        s.server_notice(&format!(
            "{nick} used operator override on {name}: INVITE {target_nick}"
        ));
    }
    s.channels
        .get_mut(&k)
        .expect("checked above")
        .invites
        .insert(target);
    s.numeric(id, RPL_INVITING, [target_nick.as_str(), name.as_str()]);
    if let Some(away) = s.user(target).away.clone() {
        s.numeric(id, RPL_AWAY, [target_nick.as_str(), away.as_str()]);
    }
    // invite-notify: members who could have sent this invite themselves
    // see it too (in a +i channel, % and up).
    let ch = &s.channels[&k];
    let invite_only = ch.has(modes::INVITE_ONLY);
    let watchers: Vec<UserId> = ch
        .members
        .iter()
        .filter(|&(&m, r)| m != uid && (!invite_only || r.at_least(MODERATOR)))
        .map(|(&m, _)| m)
        .collect();
    let mut to = s.sessions_of([target]);
    to.extend(s.with_cap(s.sessions_of(watchers), INVITE_NOTIFY));
    let event = s.event_from(uid, "INVITE", [target_nick, name]);
    s.deliver(&event, to);
}

pub fn kick(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let uid = s.session(id).user;
    let k = key(&p[0]);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [p[0].as_str(), "No such channel"]);
        return;
    };
    let name = ch.name.clone();
    // Operators may kick anyone anywhere (override), which is announced.
    let oper = s.user(uid).oper.is_some();
    let actor = match ch.ranks(uid) {
        Some(r) => r,
        None if oper => Ranks::default(),
        None => {
            s.numeric(
                id,
                ERR_NOTONCHANNEL,
                [name.as_str(), "You're not on that channel"],
            );
            return;
        }
    };
    if !actor.at_least(MODERATOR) && !oper {
        s.numeric(
            id,
            ERR_CHANOPRIVSNEEDED,
            [name.as_str(), "You're not channel operator"],
        );
        return;
    }
    let reason = match p.get(2).filter(|r| !r.is_empty()) {
        Some(r) => truncate(r, s.config.limits.kick_len).to_string(),
        None => s.user(uid).nick().to_string(),
    };
    for nick in items(&p[1]) {
        let Some(ch) = s.channels.get(&k) else {
            return; // emptied by kicking oneself
        };
        let target = s.find_nick(nick).filter(|t| ch.is_member(*t));
        let Some(target) = target else {
            s.numeric(
                id,
                ERR_USERNOTINCHANNEL,
                [nick, name.as_str(), "They aren't on that channel"],
            );
            continue;
        };
        let allowed = rank::can_kick(actor, ch.ranks(target).unwrap_or_default());
        if !allowed && !oper {
            s.numeric(
                id,
                ERR_CHANOPRIVSNEEDED,
                [name.as_str(), "You're not channel operator"],
            );
            continue;
        }
        let target_nick = s.user(target).nick().to_string();
        if !allowed {
            let nick = s.user(uid).nick().to_string();
            s.server_notice(&format!(
                "{nick} used operator override on {name}: KICK {target_nick}"
            ));
        }
        let event = s.event_from(
            uid,
            "KICK",
            [name.as_str(), target_nick.as_str(), reason.as_str()],
        );
        let to = s.channel_sessions(&k, None);
        s.deliver(&event, to);
        s.leave_channel(target, &k);
    }
}

/// `KNOCK <#channel> [:message]`: ask an invite-only channel for an invite.
/// Members who could invite (`%` and up) are told; once a minute per
/// channel.
pub fn knock(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    let uid = s.session(id).user;
    let k = key(&p[0]);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [p[0].as_str(), "No such channel"]);
        return;
    };
    let name = ch.name.clone();
    let prefix = s.user(uid).prefix();
    let masks = s.user(uid).ban_prefixes();
    let refusal = if ch.is_member(uid) {
        Some((ERR_KNOCKONCHAN, "You're already on that channel"))
    } else if !ch.has(modes::INVITE_ONLY) {
        Some((ERR_CHANOPEN, "Channel is open"))
    } else if ch.is_banned(&masks) {
        Some((ERR_BANNEDFROMCHAN, "Cannot knock: you are banned"))
    } else {
        None
    };
    if let Some((numeric, text)) = refusal {
        s.numeric(id, numeric, [name.as_str(), text]);
        return;
    }
    let now = s.now.instant;
    let minute = std::time::Duration::from_secs(60);
    let u = s.user_mut(uid);
    u.knocks.retain(|(_, at)| now.duration_since(*at) < minute);
    if u.knocks.iter().any(|(c, _)| *c == k) {
        s.numeric(
            id,
            ERR_TOOMANYKNOCK,
            [name.as_str(), "Too many KNOCKs (channel)"],
        );
        return;
    }
    u.knocks.push((k.clone(), now));
    let message = match p.get(1).filter(|m| !m.is_empty()) {
        Some(m) => format!("has asked for an invite ({m})"),
        None => "has asked for an invite".into(),
    };
    let ch = &s.channels[&k];
    let mut helpers: Vec<UserId> = ch
        .members
        .iter()
        .filter(|(_, r)| r.at_least(MODERATOR))
        .map(|(&m, _)| m)
        .collect();
    helpers.sort_unstable();
    for session in s.sessions_of(helpers) {
        s.numeric(
            session,
            RPL_KNOCK,
            [name.as_str(), prefix.as_str(), message.as_str()],
        );
    }
    s.numeric(
        id,
        RPL_KNOCKDLVR,
        [name.as_str(), "Your KNOCK has been delivered"],
    );
}
