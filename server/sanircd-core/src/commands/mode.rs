//! MODE, for channels and for the user themselves.

use sanirc_proto::IrcKey;
use sanirc_proto::mode::{parse_channel_modes, parse_user_modes};
use sanirc_proto::numeric::*;

use crate::channel::ListEntry;
use crate::core::{CASEMAPPING, Core, key};
use crate::mask::Mask;
use crate::modes;
use crate::module::HookCall;
use crate::names::{is_channel, truncate};
use crate::rank;
use crate::server::{Server, SessionId};

/// The longest channel key kept; longer ones are cut.
const KEY_LEN: usize = 32;

pub fn mode(srv: &mut Server, id: SessionId, p: &[String]) {
    if is_channel(&p[0]) {
        channel_mode(&mut srv.core, id, p);
    } else {
        user_mode(&mut srv.core, id, p);
    }
}

/// Applied changes, collected into one `+ab-c args…` line.
#[derive(Default)]
struct ModeLine {
    letters: String,
    args: Vec<String>,
    sign: Option<bool>,
}

impl ModeLine {
    fn push(&mut self, set: bool, letter: u8, arg: Option<String>) {
        if self.sign != Some(set) {
            self.letters.push(if set { '+' } else { '-' });
            self.sign = Some(set);
        }
        self.letters.push(letter as char);
        self.args.extend(arg);
    }

    fn is_empty(&self) -> bool {
        self.letters.is_empty()
    }
}

/// A parameter that can stand in the middle of a line unchanged.
fn plain_param(s: &str) -> bool {
    !s.is_empty() && !s.contains(' ') && !s.starts_with(':')
}

fn user_mode(s: &mut Core, id: SessionId, p: &[String]) {
    let uid = s.session(id).user;
    let me = s.user(uid).nick().to_string();
    if key(&p[0]) != key(&me) {
        if s.find_nick(&p[0]).is_some() {
            s.numeric(id, ERR_USERSDONTMATCH, ["Cant change mode for other users"]);
        } else {
            s.numeric(id, ERR_NOSUCHNICK, [p[0].as_str(), "No such nick/channel"]);
        }
        return;
    }
    let Some(modestr) = p.get(1) else {
        let current = s.user(uid).mode_letters();
        s.numeric(id, RPL_UMODEIS, [current]);
        return;
    };
    let mut out = ModeLine::default();
    let mut unknown = false;
    let mut host_changes = false;
    let cloaking = s.config.cloak.is_some();
    for change in parse_user_modes(modestr.as_bytes()) {
        if change.mode == b'i' {
            if s.user(uid).invisible != change.set {
                s.set_invisible(uid, change.set);
                out.push(change.set, b'i', None);
            }
            continue;
        }
        let u = s.user_mut(uid);
        match (change.mode, change.set) {
            // Only OPER makes an operator; giving it up takes +s along.
            (b'o', true) => {}
            (b'o', false) => {
                if u.oper.take().is_some() {
                    out.push(false, b'o', None);
                    if std::mem::take(&mut u.snotices) {
                        out.push(false, b's', None);
                    }
                }
            }
            (b's', set) => {
                if u.snotices != set && (!set || u.oper.is_some()) {
                    u.snotices = set;
                    out.push(set, b's', None);
                }
            }
            (b'w', set) => {
                if u.wallops != set {
                    u.wallops = set;
                    out.push(set, b'w', None);
                }
            }
            // The cloak; the host changes after the MODE line went out.
            (b'x', set) if cloaking => {
                if u.cloaked != set {
                    u.cloaked = set;
                    out.push(set, b'x', None);
                    host_changes = true;
                }
            }
            _ => unknown = true,
        }
    }
    if unknown {
        s.numeric(id, ERR_UMODEUNKNOWNFLAG, ["Unknown MODE flag"]);
    }
    if !out.is_empty() {
        let event = s.event_from(uid, "MODE", [me, out.letters]);
        let to = s.sessions_of([uid]);
        s.deliver(&event, to);
    }
    if host_changes {
        s.refresh_host(uid);
    }
}

fn channel_mode(s: &mut Core, id: SessionId, p: &[String]) {
    let uid = s.session(id).user;
    let k = key(&p[0]);
    let Some(ch) = s.channels.get(&k) else {
        s.numeric(id, ERR_NOSUCHCHANNEL, [p[0].as_str(), "No such channel"]);
        return;
    };
    let name = ch.name.clone();
    let Some(modestr) = p.get(1) else {
        let mut params = vec![name.clone()];
        params.extend(ch.mode_string(ch.is_member(uid)));
        let created = ch.created.to_string();
        s.numeric(id, RPL_CHANNELMODEIS, params);
        s.numeric(id, RPL_CREATIONTIME, [name, created]);
        return;
    };

    let args: Vec<Vec<u8>> = p[2..].iter().map(|a| a.clone().into_bytes()).collect();
    let changes = parse_channel_modes(modestr.as_bytes(), &args, &s.chanmodes, &s.prefix);
    let actor = ch.ranks(uid);
    // Operators may do anything here (override), which is announced.
    let oper = s.user(uid).oper.is_some();
    let mut overridden = false;
    let prefix = s.user(uid).prefix();
    let now_unix = s.now.unix();
    let limits = s.config.limits.clone();

    let mut out = ModeLine::default();
    let mut need_privs = false;
    let mut unknown: Vec<u8> = Vec::new();
    let mut listed: Vec<u8> = Vec::new();
    let mut with_param = 0;
    for change in changes {
        let arg = change
            .arg
            .as_deref()
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .filter(|a| !a.is_empty());
        let letter = change.mode;
        let is_list = modes::by_letter(letter).is_some_and(|m| m.kind == modes::Kind::List);
        if is_list && arg.is_none() {
            if !listed.contains(&letter) {
                show_list(s, id, &k, letter);
                listed.push(letter);
            }
            continue;
        }
        let rank_def = rank::by_mode(letter);
        let required = match (rank_def, modes::by_letter(letter)) {
            (Some(r), _) => r.granted_by,
            (None, Some(m)) => m.required,
            (None, None) => {
                if !unknown.contains(&letter) {
                    unknown.push(letter);
                    let text = (letter as char).to_string();
                    s.numeric(
                        id,
                        ERR_UNKNOWNMODE,
                        [text.as_str(), "is unknown mode char to me"],
                    );
                }
                continue;
            }
        };
        // Anyone may give up their own rank.
        let self_demote = rank_def.is_some()
            && !change.set
            && arg.as_deref().and_then(|n| s.find_nick(n)) == Some(uid);
        if !self_demote && !actor.is_some_and(|r| r.at_least(required)) {
            if !oper {
                need_privs = true;
                continue;
            }
            overridden = true;
        }
        if arg.is_some() {
            if with_param >= limits.modes_per_command {
                continue;
            }
            with_param += 1;
        }

        if let Some(r) = rank_def {
            let Some(nick) = arg else {
                continue;
            };
            let found = s.find_nick(&nick);
            let Some(target) = found.filter(|t| s.channels[&k].is_member(*t)) else {
                if found.is_none() {
                    s.numeric(id, ERR_NOSUCHNICK, [nick.as_str(), "No such nick/channel"]);
                } else {
                    s.numeric(
                        id,
                        ERR_USERNOTINCHANNEL,
                        [nick.as_str(), name.as_str(), "They aren't on that channel"],
                    );
                }
                continue;
            };
            let target_nick = s.user(target).nick().to_string();
            let ch = s.channels.get_mut(&k).expect("exists");
            let ranks = ch.members.get_mut(&target).expect("member");
            // Lower ranks can't take ranks from higher ones (ops still deop
            // ops).
            if !change.set && target != uid && !rank::can_demote(actor.unwrap_or_default(), *ranks)
            {
                if !oper {
                    need_privs = true;
                    continue;
                }
                overridden = true;
            }
            if ranks.set(r.rank, change.set) {
                out.push(change.set, letter, Some(target_nick));
            }
            continue;
        }

        match letter {
            modes::BAN | modes::EXCEPT | modes::INVEX => {
                // Lenient (wildcards anywhere, CIDR normalized); a bad one is
                // skipped, except that any text removes the entry it names.
                let raw = arg.unwrap_or_default();
                let parsed = match Mask::parse_channel(&raw) {
                    Ok(m) => m,
                    Err(_) if !change.set => Mask::glob_ban(&raw),
                    Err(_) => continue,
                };
                let ban = parsed.to_string();
                if !plain_param(&ban) {
                    continue;
                }
                let ch = &s.channels[&k];
                let pos = ch
                    .list(letter)
                    .iter()
                    .position(|b| CASEMAPPING.eq(b.mask.as_bytes(), ban.as_bytes()));
                if change.set {
                    if pos.is_some() {
                        continue;
                    }
                    // One limit for all lists together (MAXLIST=beI:n).
                    if ch.list_entries() >= limits.max_list {
                        let mode = (letter as char).to_string();
                        s.numeric(
                            id,
                            ERR_BANLISTFULL,
                            [name.as_str(), mode.as_str(), "Channel list is full"],
                        );
                        continue;
                    }
                    s.channels
                        .get_mut(&k)
                        .expect("exists")
                        .list_mut(letter)
                        .push(ListEntry {
                            mask: ban.clone(),
                            parsed,
                            setter: prefix.clone(),
                            set_at: now_unix,
                        });
                    out.push(true, letter, Some(ban));
                } else if let Some(i) = pos {
                    let entry = s
                        .channels
                        .get_mut(&k)
                        .expect("exists")
                        .list_mut(letter)
                        .remove(i);
                    out.push(false, letter, Some(entry.mask));
                }
            }
            modes::KEY => {
                let ch = s.channels.get_mut(&k).expect("exists");
                if change.set {
                    let Some(new) = arg
                        .map(|a| truncate(&a, KEY_LEN).to_string())
                        .filter(|a| plain_param(a) && !a.contains(','))
                    else {
                        continue;
                    };
                    if ch.key.as_ref() != Some(&new) {
                        ch.key = Some(new.clone());
                        out.push(true, letter, Some(new));
                    }
                } else if ch.key.take().is_some() {
                    out.push(false, letter, Some("*".into()));
                }
            }
            modes::LIMIT => {
                let ch = s.channels.get_mut(&k).expect("exists");
                if change.set {
                    let Some(n) = arg.and_then(|a| a.parse::<usize>().ok()).filter(|&n| n > 0)
                    else {
                        continue;
                    };
                    if ch.limit != Some(n) {
                        ch.limit = Some(n);
                        out.push(true, letter, Some(n.to_string()));
                    }
                } else if ch.limit.take().is_some() {
                    out.push(false, letter, None);
                }
            }
            flag => {
                let ch = s.channels.get_mut(&k).expect("exists");
                let changed = if change.set {
                    ch.flags.insert(flag)
                } else {
                    ch.flags.remove(&flag)
                };
                if changed {
                    out.push(change.set, flag, None);
                }
            }
        }
    }

    if need_privs {
        s.numeric(
            id,
            ERR_CHANOPRIVSNEEDED,
            [name.as_str(), "You're not channel operator"],
        );
    }
    if !out.is_empty() {
        // Anything but ranks is part of what a registered channel keeps.
        let state_changed = out
            .letters
            .bytes()
            .any(|c| c != b'+' && c != b'-' && rank::by_mode(c).is_none());
        if state_changed && s.channels[&k].registered {
            s.hooks.push_back(HookCall::ChannelChanged {
                channel: name.clone(),
            });
        }
        let mut params = vec![name.clone(), out.letters];
        params.extend(out.args);
        if overridden {
            let nick = s.user(uid).nick().to_string();
            let what = params[1..].join(" ");
            s.server_notice(&format!(
                "{nick} used operator override on {name}: MODE {what}"
            ));
        }
        let event = s.event_from(uid, "MODE", params);
        let to = s.channel_sessions(&k, None);
        s.deliver(&event, to);
    }
}

/// A list mode's entries: `367`/`368` for bans (anyone who may see the
/// channel), `348`/`349` for ban exceptions and `346`/`347` for invite
/// exceptions (`%` and up, or operators: they tell who gets in).
fn show_list(s: &mut Core, id: SessionId, k: &IrcKey, letter: u8) {
    let uid = s.session(id).user;
    let ch = &s.channels[k];
    let name = ch.name.clone();
    let (entry, end, text) = match letter {
        modes::EXCEPT => (
            RPL_EXCEPTLIST,
            RPL_ENDOFEXCEPTLIST,
            "End of channel exception list",
        ),
        modes::INVEX => (
            RPL_INVITELIST,
            RPL_ENDOFINVITELIST,
            "End of channel invite list",
        ),
        _ => (RPL_BANLIST, RPL_ENDOFBANLIST, "End of channel ban list"),
    };
    if letter != modes::BAN
        && !ch.ranks(uid).is_some_and(|r| r.at_least(rank::MODERATOR))
        && s.user(uid).oper.is_none()
    {
        s.numeric(
            id,
            ERR_CHANOPRIVSNEEDED,
            [name.as_str(), "You're not channel operator"],
        );
        return;
    }
    let rows: Vec<[String; 4]> = if ch.is_member(uid) || !ch.has(modes::SECRET) {
        ch.list(letter)
            .iter()
            .map(|b| {
                [
                    name.clone(),
                    b.mask.clone(),
                    b.setter.clone(),
                    b.set_at.to_string(),
                ]
            })
            .collect()
    } else {
        Vec::new()
    };
    for row in rows {
        s.numeric(id, entry, row);
    }
    s.numeric(id, end, [name.as_str(), text]);
}
