//! JOIN, PART, TOPIC, NAMES, LIST, INVITE, KICK.

use sanirc_proto::numeric::*;

use super::items;
use crate::channel::{Channel, Topic};
use crate::modes;
use crate::names::{is_channel, truncate, valid_channel};
use crate::rank::{self, MODERATOR, OPERATOR, Ranks};
use crate::server::{ClientId, Server, Time, key};

pub fn join(s: &mut Server, id: ClientId, p: &[String], now: Time) {
    if p[0] == "0" {
        let chans = s.client(id).channels.clone();
        for k in chans {
            let name = s.channels[&k].name.clone();
            part_one(s, id, &name, None);
        }
        return;
    }
    let mut keys = p.get(1).map(|k| k.split(',')).into_iter().flatten();
    for name in items(&p[0]) {
        let given = keys.next().filter(|k| !k.is_empty());
        join_one(s, id, name, given, now);
    }
}

fn join_one(s: &mut Server, id: ClientId, name: &str, given_key: Option<&str>, now: Time) {
    if !is_channel(name) {
        s.numeric(id, ERR_NOSUCHCHANNEL, [name, "No such channel"]);
        return;
    }
    if !valid_channel(name, s.config.limits.channel_len) {
        s.numeric(id, ERR_BADCHANMASK, [name, "Bad Channel Mask"]);
        return;
    }
    let k = key(name);
    let client = s.client(id);
    if client.channels.contains(&k) {
        return;
    }
    if client.channels.len() >= s.config.limits.channels_per_client {
        s.numeric(
            id,
            ERR_TOOMANYCHANNELS,
            [name, "You have joined too many channels"],
        );
        return;
    }
    let prefix = client.prefix();
    match s.channels.get_mut(&k) {
        Some(ch) => {
            let invited = ch.invites.contains(&id);
            let refusal = if ch.is_banned(&prefix) {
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
            if let Some((numeric, text)) = refusal {
                let name = ch.name.clone();
                s.numeric(id, numeric, [name.as_str(), text]);
                return;
            }
            ch.invites.remove(&id);
            ch.members.insert(id, Ranks::default());
        }
        None => {
            let mut ch = Channel::new(name.to_string(), now.unix);
            ch.members.insert(id, Ranks::of(OPERATOR));
            s.channels.insert(k.clone(), ch);
        }
    }
    s.client_mut(id).channels.push(k.clone());

    let ch = &s.channels[&k];
    let name = ch.name.clone();
    let line = s.line(Some(&prefix), "JOIN", [&name]);
    let members: Vec<ClientId> = ch.members.keys().copied().collect();
    for m in members {
        s.send_line(m, &line);
    }
    send_topic(s, id, &k, false);
    s.names(id, &name);
}

/// `332` + `333`, or with `always` also `331` when there is no topic.
fn send_topic(s: &mut Server, id: ClientId, k: &sanirc_proto::IrcKey, always: bool) {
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

pub fn part(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let reason = p.get(1).filter(|r| !r.is_empty()).cloned();
    for name in items(&p[0]) {
        part_one(s, id, name, reason.as_deref());
    }
}

fn part_one(s: &mut Server, id: ClientId, name: &str, reason: Option<&str>) {
    let k = key(name);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [name, "No such channel"]);
        return;
    };
    if !ch.is_member(id) {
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
    let line = s.line(Some(&s.client(id).prefix()), "PART", params);
    let members: Vec<ClientId> = ch.members.keys().copied().collect();
    for m in members {
        s.send_line(m, &line);
    }
    s.leave_channel(id, &k);
}

pub fn topic(s: &mut Server, id: ClientId, p: &[String], now: Time) {
    let k = key(&p[0]);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [p[0].as_str(), "No such channel"]);
        return;
    };
    let name = ch.name.clone();
    let ranks = ch.ranks(id);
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
    let Some(ranks) = ranks else {
        s.numeric(
            id,
            ERR_NOTONCHANNEL,
            [name.as_str(), "You're not on that channel"],
        );
        return;
    };
    if ch.has(modes::TOPIC_LOCK) && !ranks.at_least(MODERATOR) {
        s.numeric(
            id,
            ERR_CHANOPRIVSNEEDED,
            [name.as_str(), "You're not channel operator"],
        );
        return;
    }
    let text = truncate(text, s.config.limits.topic_len).to_string();
    let prefix = s.client(id).prefix();
    let line = s.line(Some(&prefix), "TOPIC", [name.as_str(), text.as_str()]);
    let ch = s.channels.get_mut(&k).expect("checked above");
    ch.topic = (!text.is_empty()).then_some(Topic {
        text,
        setter: prefix,
        set_at: now.unix,
    });
    let members: Vec<ClientId> = ch.members.keys().copied().collect();
    for m in members {
        s.send_line(m, &line);
    }
}

pub fn names(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let Some(arg) = p.first() else {
        s.numeric(id, RPL_ENDOFNAMES, ["*", "End of /NAMES list"]);
        return;
    };
    for name in items(arg) {
        s.names(id, name);
    }
}

pub fn list(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let wanted: Option<Vec<_>> = p.first().map(|a| items(a).map(key).collect());
    let rows: Vec<[String; 3]> = s
        .channels
        .iter()
        .filter(|(k, _)| wanted.as_ref().is_none_or(|w| w.contains(k)))
        .filter(|(_, ch)| !ch.has(modes::SECRET) || ch.is_member(id))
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

pub fn invite(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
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
    let Some(ranks) = ch.ranks(id) else {
        s.numeric(
            id,
            ERR_NOTONCHANNEL,
            [name.as_str(), "You're not on that channel"],
        );
        return;
    };
    let target_nick = s.client(target).nick().to_string();
    if ch.is_member(target) {
        s.numeric(
            id,
            ERR_USERONCHANNEL,
            [target_nick.as_str(), name.as_str(), "is already on channel"],
        );
        return;
    }
    if ch.has(modes::INVITE_ONLY) && !ranks.at_least(MODERATOR) {
        s.numeric(
            id,
            ERR_CHANOPRIVSNEEDED,
            [name.as_str(), "You're not channel operator"],
        );
        return;
    }
    s.channels
        .get_mut(&k)
        .expect("checked above")
        .invites
        .insert(target);
    s.numeric(id, RPL_INVITING, [target_nick.as_str(), name.as_str()]);
    if let Some(away) = s.client(target).away.clone() {
        s.numeric(id, RPL_AWAY, [target_nick.as_str(), away.as_str()]);
    }
    let prefix = s.client(id).prefix();
    s.send_to(target, Some(&prefix), "INVITE", [target_nick, name]);
}

pub fn kick(s: &mut Server, id: ClientId, p: &[String], _now: Time) {
    let k = key(&p[0]);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [p[0].as_str(), "No such channel"]);
        return;
    };
    let name = ch.name.clone();
    let Some(actor) = ch.ranks(id) else {
        s.numeric(
            id,
            ERR_NOTONCHANNEL,
            [name.as_str(), "You're not on that channel"],
        );
        return;
    };
    if !actor.at_least(MODERATOR) {
        s.numeric(
            id,
            ERR_CHANOPRIVSNEEDED,
            [name.as_str(), "You're not channel operator"],
        );
        return;
    }
    let prefix = s.client(id).prefix();
    let reason = match p.get(2).filter(|r| !r.is_empty()) {
        Some(r) => truncate(r, s.config.limits.kick_len).to_string(),
        None => s.client(id).nick().to_string(),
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
        if !rank::can_kick(actor, ch.ranks(target).unwrap_or_default()) {
            s.numeric(
                id,
                ERR_CHANOPRIVSNEEDED,
                [name.as_str(), "You're not channel operator"],
            );
            continue;
        }
        let target_nick = s.client(target).nick().to_string();
        let line = s.line(
            Some(&prefix),
            "KICK",
            [name.as_str(), target_nick.as_str(), reason.as_str()],
        );
        let members: Vec<ClientId> = ch.members.keys().copied().collect();
        for m in members {
            s.send_line(m, &line);
        }
        s.leave_channel(target, &k);
    }
}
