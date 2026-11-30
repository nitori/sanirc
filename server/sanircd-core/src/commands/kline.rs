//! Server bans (K-lines): KLINE, UNKLINE, STATS k, and the check at
//! registration. Saved through the binary's ban store, in jobs.

use sanirc_proto::numeric::*;

use super::oper::require_oper;
use crate::config::{BanChange, Kline};
use crate::core::{Core, CoreJob, JobOwner};
use crate::mask::Mask;
use crate::module::JobResult;
use crate::reply::utc_date;
use crate::server::{Server, SessionId};

/// `30m`, `2h`, `1d`, `1w`, `45s`, groups like `1h30m`, or plain seconds.
fn parse_duration(text: &str) -> Option<i64> {
    if let Ok(n) = text.parse::<i64>() {
        return (n > 0).then_some(n);
    }
    let mut total: i64 = 0;
    let mut number = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        let unit = match c.to_ascii_lowercase() {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86_400,
            'w' => 604_800,
            _ => return None,
        };
        let n: i64 = number.parse().ok()?;
        number.clear();
        total = total.checked_add(n.checked_mul(unit)?)?;
    }
    (number.is_empty() && total > 0).then_some(total)
}

/// `1d2h`, the largest units first.
fn show_duration(mut secs: i64) -> String {
    let mut out = String::new();
    for (unit, letter) in [
        (604_800, 'w'),
        (86_400, 'd'),
        (3600, 'h'),
        (60, 'm'),
        (1, 's'),
    ] {
        if secs >= unit {
            out.push_str(&format!("{}{letter}", secs / unit));
            secs %= unit;
        }
    }
    out
}

fn notice(s: &mut Core, id: SessionId, text: &str) {
    let nick = s.user_of(id).nick().to_string();
    s.reply(id, None, "NOTICE", [nick.as_str(), text]);
}

/// Save a change (as a job). `what` names it in the notice if that fails.
fn save(s: &mut Core, change: BanChange, what: String) {
    let Some(store) = s.ban_store.clone() else {
        return;
    };
    s.spawn_job_for(
        JobOwner::Core(CoreJob::SaveBan { what }),
        Box::new(move || Box::new(store(change)) as JobResult),
    );
}

/// Drop expired K-lines, saving their removal.
fn prune(s: &mut Core) {
    let now = s.now.unix();
    if !s.klines.iter().any(|k| k.expired(now)) {
        return;
    }
    let (expired, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut s.klines)
        .into_iter()
        .partition(|k| k.expired(now));
    s.klines = kept;
    for k in expired {
        let key = k.mask.userhost();
        let what = format!("the expiry of the K-line on {key}");
        save(s, BanChange::Remove(key), what);
    }
}

/// The reason, if a K-line bans `user@host`. (Whether the connection is
/// exempt is for the caller.)
pub fn banned(s: &mut Core, user: &str, host: &str) -> Option<String> {
    prune(s);
    s.klines
        .iter()
        .find(|k| k.mask.matches_userhost(user, host))
        .map(|k| k.reason.clone())
}

/// `KLINE [duration] <user@host> [:reason]`.
pub fn kline(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    if !require_oper(s, id) {
        return;
    }
    let (duration, rest) = match (p.len() >= 2).then(|| parse_duration(&p[0])).flatten() {
        Some(d) => (Some(d), &p[1..]),
        None => (None, p),
    };
    let mask = match Mask::parse_userhost(&rest[0]) {
        Ok(m) => m,
        Err(e) => return notice(s, id, &format!("KLINE: {e}")),
    };
    let key = mask.userhost();
    if mask.user.bytes().all(|b| b == b'*') && mask.host.is_everything() {
        return notice(s, id, &format!("KLINE: {key} is too broad"));
    }
    let reason = rest
        .get(1)
        .filter(|r| !r.is_empty())
        .map_or("No reason given", String::as_str)
        .to_string();
    let now = s.now.unix();
    let setter = s.user_of(id).nick().to_string();
    let kline = Kline {
        mask: mask.clone(),
        reason: reason.clone(),
        set_by: setter.clone(),
        set_at: now,
        expires: duration.map(|d| now + d),
    };
    let replaced = match s.klines.iter().position(|k| k.mask.userhost() == key) {
        Some(pos) => {
            s.klines[pos] = kline.clone();
            true
        }
        None => {
            s.klines.push(kline.clone());
            false
        }
    };
    save(s, BanChange::Add(kline), format!("the K-line on {key}"));

    // Who is online and matches: disconnected, unless an operator or exempt.
    let mut matching: Vec<_> = s
        .users
        .values()
        .filter(|u| {
            u.registered
                && u.pseudo.is_none()
                && mask.matches_userhost(u.user.as_deref().unwrap_or("*"), &u.host)
        })
        .map(|u| {
            (
                u.id,
                u.nick().to_string(),
                u.oper.is_some(),
                u.sessions.clone(),
            )
        })
        .collect();
    matching.sort_unstable_by_key(|(uid, ..)| *uid);
    let (mut hit, mut spared) = (Vec::new(), Vec::new());
    let error = format!("K-lined: {reason}");
    for (_, nick, oper, sessions) in matching {
        let exempt = sessions
            .iter()
            .all(|sid| s.sessions.get(sid).is_some_and(|x| x.exempt));
        let why: Vec<&str> = [(oper, "operator"), (exempt, "exempt")]
            .into_iter()
            .filter_map(|(yes, why)| yes.then_some(why))
            .collect();
        if !why.is_empty() {
            spared.push(format!("{nick} ({})", why.join(", ")));
        } else {
            hit.push(nick);
            for sid in sessions {
                s.remove_session(sid, "K-lined", Some(&error));
            }
        }
    }
    let how_long = match duration {
        Some(d) => format!("for {}", show_duration(d)),
        None => "permanently".into(),
    };
    let verb = if replaced { "updated the" } else { "added a" };
    let mut text = format!("{setter} {verb} K-line on {key} {how_long} ({reason})");
    if !hit.is_empty() {
        text.push_str(&format!("; disconnected: {}", hit.join(", ")));
    }
    if !spared.is_empty() {
        text.push_str(&format!("; not disconnected: {}", spared.join(", ")));
    }
    if s.config
        .connections
        .exempt
        .iter()
        .any(|e| e.covers(&mask.host))
    {
        text.push_str("; note: it only covers exempt addresses, so it won't affect anyone");
    }
    s.server_notice(&text);
}

/// `UNKLINE <user@host>`, in any notation of the same mask.
pub fn unkline(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    if !require_oper(s, id) {
        return;
    }
    let key = match Mask::parse_userhost(&p[0]) {
        Ok(m) => m.userhost(),
        Err(e) => return notice(s, id, &format!("UNKLINE: {e}")),
    };
    prune(s);
    let Some(pos) = s.klines.iter().position(|k| k.mask.userhost() == key) else {
        return notice(s, id, &format!("UNKLINE: there is no K-line on {key}"));
    };
    s.klines.remove(pos);
    save(
        s,
        BanChange::Remove(key.clone()),
        format!("the removal of the K-line on {key}"),
    );
    let nick = s.user_of(id).nick().to_string();
    s.server_notice(&format!("{nick} removed the K-line on {key}"));
}

/// `STATS <letter>`: `k` lists the K-lines (operators only).
pub fn stats(srv: &mut Server, id: SessionId, p: &[String]) {
    let s = &mut srv.core;
    if !require_oper(s, id) {
        return;
    }
    let letter: String = p[0].chars().take(1).collect();
    if letter.eq_ignore_ascii_case("k") {
        prune(s);
        for k in s.klines.clone() {
            let until = k
                .expires
                .map_or_else(|| "permanent".into(), |e| format!("until {}", utc_date(e)));
            // A middle parameter can't start with ':' (IPv6 like ::1).
            let mut host = k.mask.host.to_string();
            if host.starts_with(':') {
                host.insert(0, '0');
            }
            let info = format!("{} (set by {}, {until})", k.reason, k.set_by);
            s.numeric(
                id,
                RPL_STATSKLINE,
                ["K", host.as_str(), "*", k.mask.user.as_str(), info.as_str()],
            );
        }
    }
    s.numeric(
        id,
        RPL_ENDOFSTATS,
        [letter.as_str(), "End of /STATS report"],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("90"), Some(90));
        assert_eq!(parse_duration("30m"), Some(1800));
        assert_eq!(parse_duration("1h30m"), Some(5400));
        assert_eq!(parse_duration("1w"), Some(604_800));
        assert_eq!(parse_duration("2D"), Some(172_800));
        assert_eq!(parse_duration("0"), None);
        assert_eq!(parse_duration("1x"), None);
        assert_eq!(parse_duration("h"), None);
        assert_eq!(parse_duration("*@host"), None);
        assert_eq!(show_duration(5400), "1h30m");
        assert_eq!(show_duration(86_400 + 61), "1d1m1s");
    }
}
