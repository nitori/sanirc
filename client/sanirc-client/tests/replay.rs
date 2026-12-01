//! Replay tests: drive a `Connection` from fixture scripts.
//!
//! Fixture syntax (one directive per line, `#` comments):
//!
//! ```text
//! config k=v …     nick, alt=a,b, user, real, pass, oper=name:password, notify=a,b, autojoin=#a,#b:key,
//!                  throttle=off, ping_interval=30s, ping_timeout=120s,
//!                  sasl=plain:user:pass | sasl=external, sasl_required=true,
//!                  ctcp_version=name_1.0 (_ = space), ctcp_time=on (fixed clock),
//!                  ctcp_flood=5/30s, user_modes=+iw, hold_autojoin=on
//! connect [t]      transport connected; t = tls (default), plain, insecure
//! closed <reason>  transport closed
//! S: <line>        server sends a line (\xHH escapes allowed)
//! C: <line>        expect the client to transmit this line now (\xHH allowed)
//! C!               expect nothing more to transmit right now
//! C*               discard everything pending
//! X: <cmd> …       client command: join, part, msg, notice, me, topic, nick, quit, raw,
//!                  request <id> <line>, oper, autojoin, notify+ <nick>, notify- <nick>,
//!                  typing <target> <state> (\n allowed)
//! T: +5s           advance the clock; fire the timer once if due
//! E: <summary>     next event (raw lines and ServerText skipped unless asked for)
//! E!               no further (non-raw, non-ServerText) events
//! A: <assertion>   nick, caps, members, topic, user, account, chanmodes, umodes [offered],
//!                  nochannel, closed, open
//! ```

use std::path::Path;
use std::time::{Duration, Instant};

use sanirc_client::{
    ClientCommand, Connection, ConnectionConfig, Event, MessageKind, SaslConfig, SaslMechanism,
    Security,
};

#[test]
fn fixtures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "irc"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no fixtures found");

    let mut failures = Vec::new();
    for path in &paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let script = std::fs::read_to_string(path).unwrap();
        if let Err((line, msg)) = run(&script) {
            failures.push(format!("{name}:{line}: {msg}"));
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

type Failure = (usize, String);

struct Harness {
    conn: Option<Connection>,
    base: Instant,
    now: Instant,
}

impl Harness {
    fn conn(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("`config` must come first")
    }

    fn next_event(&mut self, want_server_text: bool) -> Option<Event> {
        loop {
            match self.conn().poll_event()? {
                Event::RawIn(_) | Event::RawOut(_) => {}
                Event::ServerText(_) if !want_server_text => {}
                e => return Some(e),
            }
        }
    }
}

fn run(script: &str) -> Result<(), Failure> {
    let base = Instant::now();
    let mut h = Harness {
        conn: None,
        base,
        now: base,
    };
    for (i, raw) in script.lines().enumerate() {
        let lineno = i + 1;
        let line = raw.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        step(&mut h, line).map_err(|m| (lineno, m))?;
    }
    Ok(())
}

fn step(h: &mut Harness, line: &str) -> Result<(), String> {
    let now = h.now;
    if let Some(rest) = line.strip_prefix("config") {
        h.conn = Some(Connection::new(parse_config(rest.trim())?, h.base));
    } else if let Some(rest) = line.strip_prefix("connect") {
        let security = match rest.trim() {
            "" | "tls" => Security::Tls,
            "plain" => Security::Plaintext,
            "insecure" => Security::TlsUnverified,
            other => return Err(format!("unknown transport {other:?}")),
        };
        h.conn().handle_connected(now, security);
    } else if let Some(reason) = line.strip_prefix("closed ") {
        h.conn().handle_closed(reason);
    } else if let Some(rest) = line.strip_prefix("S: ") {
        let mut bytes = unescape(rest);
        bytes.extend_from_slice(b"\r\n");
        h.conn().handle_bytes(&bytes, now);
    } else if let Some(rest) = line.strip_prefix("C: ") {
        let mut want = unescape(rest);
        want.extend_from_slice(b"\r\n");
        match h.conn().poll_transmit(now) {
            Some(got) if got == want => {}
            Some(got) => {
                return Err(format!(
                    "expected {:?}, sent {:?}",
                    lossy(&want),
                    lossy(&got)
                ));
            }
            None => return Err(format!("expected {:?}, nothing sent", lossy(&want))),
        }
    } else if line == "C!" {
        if let Some(got) = h.conn().poll_transmit(now) {
            return Err(format!("expected no output, sent {:?}", lossy(&got)));
        }
    } else if line == "C*" {
        while h.conn().poll_transmit(now).is_some() {}
    } else if let Some(rest) = line.strip_prefix("X: ") {
        let cmd = parse_command(rest)?;
        h.conn().command(cmd);
    } else if let Some(rest) = line.strip_prefix("T: +") {
        h.now += parse_duration(rest)?;
        let now = h.now;
        if h.conn().poll_timeout().is_some_and(|t| t <= now) {
            h.conn().handle_timeout(now);
        }
    } else if let Some(want) = line.strip_prefix("E: ") {
        let want_st = want.starts_with("ServerText");
        let got = h
            .next_event(want_st)
            .ok_or_else(|| format!("expected event {want:?}, none left"))?;
        // Fixture lines are right-trimmed, so compare trimmed summaries.
        let got = summarize(h.conn(), &got).trim_end().to_string();
        if got != want {
            return Err(format!("expected event {want:?}, got {got:?}"));
        }
    } else if line == "E!" {
        if let Some(e) = h.next_event(false) {
            return Err(format!(
                "expected no events, got {:?}",
                summarize(h.conn(), &e)
            ));
        }
    } else if let Some(rest) = line.strip_prefix("A: ") {
        assert_state(h.conn(), rest)?;
    } else {
        return Err(format!("unknown directive {line:?}"));
    }
    Ok(())
}

fn parse_config(spec: &str) -> Result<ConnectionConfig, String> {
    let mut cfg = ConnectionConfig::new("nick");
    for kv in spec.split_whitespace() {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| format!("bad config entry {kv:?}"))?;
        match k {
            "nick" => {
                cfg.nick = v.into();
                cfg.username = v.into();
                cfg.realname = v.into();
            }
            "alt" => cfg.alt_nicks = v.split(',').map(String::from).collect(),
            "user" => cfg.username = v.into(),
            "real" => cfg.realname = v.into(),
            "pass" => cfg.password = Some(v.into()),
            "notify" => cfg.notify = v.split(',').map(String::from).collect(),
            "oper" => {
                let (name, password) = v.split_once(':').ok_or("oper=name:password")?;
                cfg.oper = Some(sanirc_client::OperConfig {
                    name: name.into(),
                    password: password.into(),
                });
            }
            "autojoin" => {
                cfg.autojoin = v
                    .split(',')
                    .map(|c| match c.split_once(':') {
                        Some((c, k)) => (c.into(), Some(k.into())),
                        None => (c.into(), None),
                    })
                    .collect()
            }
            "throttle" if v == "off" => cfg.throttle = None,
            "user_modes" => cfg.user_modes = Some(v.into()),
            "hold_autojoin" if v == "on" => cfg.hold_autojoin = true,
            "sasl" => {
                let mechanism = match v.split(':').collect::<Vec<_>>().as_slice() {
                    ["plain", user, pass] => SaslMechanism::Plain {
                        username: user.to_string(),
                        password: pass.to_string(),
                    },
                    ["external"] => SaslMechanism::External,
                    _ => return Err(format!("bad sasl spec {v:?}")),
                };
                cfg.sasl = Some(SaslConfig {
                    mechanism,
                    required: false,
                });
            }
            "sasl_required" => {
                let sasl = cfg.sasl.as_mut().ok_or("sasl_required before sasl")?;
                sasl.required = v == "true";
            }
            "ping_interval" => cfg.ping_interval = parse_duration(v)?,
            "ping_timeout" => cfg.ping_timeout = parse_duration(v)?,
            // `_` stands for a space.
            "ctcp_version" => cfg.ctcp.version = Some(v.replace('_', " ")),
            // A fixed clock: 2026-12-01 01:02:03 at +01:00.
            "ctcp_time" if v == "on" => {
                cfg.ctcp.clock = Some(|| {
                    jiff::civil::date(2026, 12, 1)
                        .at(1, 2, 3, 0)
                        .to_zoned_datetime(jiff::tz::TimeZone::fixed(jiff::tz::offset(1)))
                        .unwrap()
                })
            }
            "ctcp_flood" => {
                let (count, window) = v.split_once('/').ok_or("ctcp_flood=<count>/<window>")?;
                cfg.ctcp.flood_count = count.parse().map_err(|_| "bad ctcp_flood count")?;
                cfg.ctcp.flood_window = parse_duration(window)?;
            }
            _ => return Err(format!("unknown config key {k:?}")),
        }
    }
    Ok(cfg)
}

fn parse_command(spec: &str) -> Result<ClientCommand, String> {
    let spec = String::from_utf8(unescape(spec)).map_err(|e| e.to_string())?;
    let (verb, rest) = spec.split_once(' ').unwrap_or((spec.as_str(), ""));
    let (arg, text) = rest.split_once(' ').unwrap_or((rest, ""));
    let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let cmd = match verb {
        "join" => ClientCommand::Join {
            channel: arg.into(),
            key: opt(text).map(String::into_bytes),
        },
        "part" => ClientCommand::Part {
            channel: arg.into(),
            reason: opt(text),
        },
        "msg" => ClientCommand::Privmsg {
            target: arg.into(),
            text: text.into(),
        },
        "notice" => ClientCommand::Notice {
            target: arg.into(),
            text: text.into(),
        },
        "me" => ClientCommand::Action {
            target: arg.into(),
            text: text.into(),
        },
        "topic" => ClientCommand::Topic {
            channel: arg.into(),
            topic: opt(text),
        },
        "nick" => ClientCommand::Nick(arg.into()),
        "quit" => ClientCommand::Quit(opt(rest)),
        "raw" => ClientCommand::Raw(rest.into()),
        "oper" => ClientCommand::Oper,
        "autojoin" => ClientCommand::Autojoin,
        "notify+" => ClientCommand::NotifyAdd(arg.into()),
        "typing" => ClientCommand::Typing {
            target: arg.into(),
            state: sanirc_client::Typing::from_value(text)
                .ok_or("typing <target> active|paused|done")?,
        },
        "notify-" => ClientCommand::NotifyRemove(arg.into()),
        "request" => ClientCommand::Request {
            line: text.into(),
            id: arg.parse().map_err(|e| format!("request id: {e}"))?,
        },
        _ => return Err(format!("unknown command {verb:?}")),
    };
    Ok(cmd)
}

fn parse_duration(s: &str) -> Result<Duration, String> {
    let err = || format!("bad duration {s:?}");
    if let Some(ms) = s.strip_suffix("ms") {
        return ms.parse().map(Duration::from_millis).map_err(|_| err());
    }
    if let Some(sec) = s.strip_suffix('s') {
        return sec.parse().map(Duration::from_secs).map_err(|_| err());
    }
    if let Some(min) = s.strip_suffix('m') {
        return min
            .parse::<u64>()
            .map(|m| Duration::from_secs(m * 60))
            .map_err(|_| err());
    }
    Err(err())
}

/// `\xHH` and `\n` escapes.
fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i + 2..i + 4)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if b[i] == b'\\'
            && b.get(i + 1) == Some(&b'x')
            && let Some(v) = hex
        {
            out.push(v);
            i += 4;
            continue;
        }
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'n') {
            out.push(b'\n');
            i += 2;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn summarize(conn: &Connection, e: &Event) -> String {
    let d = |b: &[u8]| conn.decode(b).into_owned();
    let flag = |is_self: bool| if is_self { " (self)" } else { "" };
    match e {
        Event::RawIn(b) => format!("RawIn {}", d(b)),
        Event::RawOut(b) => format!("RawOut {}", d(b)),
        Event::Registered { nick } => format!("Registered {}", d(nick)),
        Event::Caps { enabled } => format!("Caps {}", enabled.join(" ")),
        Event::SaslSucceeded => "SaslSucceeded".to_string(),
        Event::SaslFailed { reason } => format!("SaslFailed {reason}"),
        Event::Message(m) => {
            let kind = match &m.kind {
                MessageKind::Privmsg => "PRIVMSG".to_string(),
                MessageKind::Notice => "NOTICE".to_string(),
                MessageKind::Action => "ACTION".to_string(),
                MessageKind::Ctcp { command } => format!("CTCP:{}", d(command)),
                MessageKind::CtcpReply { command } => format!("CTCPREPLY:{}", d(command)),
            };
            let src = m.source.as_ref().map_or("-".to_string(), |s| d(s.nick()));
            let pending = m
                .pending
                .map_or(String::new(), |id| format!(" [pending {id}]"));
            format!(
                "Message {kind} {src} -> {}: {}{}{pending}",
                d(&m.target),
                d(&m.text),
                flag(m.from_self)
            )
        }
        Event::Echo { id, msgid, .. } => {
            format!("Echo {id} {}", msgid.as_deref().unwrap_or("-"))
        }
        Event::EchoLate { id } => format!("EchoLate {id}"),
        Event::RequestDone { id } => format!("RequestDone {id}"),
        Event::CtcpFlood { pause } => format!("CtcpFlood {}s", pause.as_secs()),
        Event::Typing {
            source,
            target,
            state,
        } => format!(
            "Typing {} -> {} {}",
            d(source.nick()),
            d(target),
            state.value()
        ),
        Event::RealnameChanged { source, realname } => {
            format!("Realname {} {}", d(source.nick()), d(realname))
        }
        Event::Invited {
            source,
            target,
            channel,
        } => format!("Invited {} {} {}", d(source.nick()), d(target), d(channel)),
        Event::Notify {
            nick,
            online,
            initial,
            ..
        } => format!(
            "Notify {} {}{}",
            d(nick),
            if *online { "online" } else { "offline" },
            if *initial { " (initial)" } else { "" }
        ),
        Event::EchoFailed { id, reason } => format!("EchoFailed {id} {reason}"),
        Event::EchoAbandoned { id } => format!("EchoAbandoned {id}"),
        Event::Joined {
            channel,
            source,
            is_self,
            ..
        } => {
            format!(
                "Joined {} {}{}",
                d(channel),
                d(source.nick()),
                flag(*is_self)
            )
        }
        Event::Parted {
            channel,
            source,
            is_self,
            ..
        } => {
            format!(
                "Parted {} {}{}",
                d(channel),
                d(source.nick()),
                flag(*is_self)
            )
        }
        Event::Kicked {
            channel,
            by,
            target,
            is_self,
            ..
        } => {
            let by = by.as_ref().map_or("-".to_string(), |s| d(s.nick()));
            format!(
                "Kicked {} {} by {}{}",
                d(channel),
                d(target),
                by,
                flag(*is_self)
            )
        }
        Event::Quit {
            source, channels, ..
        } => {
            let chans: Vec<String> = channels.iter().map(|c| d(c)).collect();
            format!("Quit {} [{}]", d(source.nick()), chans.join(","))
        }
        Event::NickChanged {
            old, new, is_self, ..
        } => {
            format!("Nick {} -> {}{}", d(old), d(new), flag(*is_self))
        }
        Event::Topic {
            channel,
            topic,
            by,
            changed,
        } => {
            let by = match (changed, by) {
                (true, Some(b)) => format!(" by {}", d(b)),
                _ => String::new(),
            };
            format!("Topic {}: {}{}", d(channel), d(topic), by)
        }
        Event::TopicWhoTime {
            channel, setter, ..
        } => format!("TopicWhoTime {} {}", d(channel), d(setter)),
        Event::Mode {
            target, changes, ..
        } => {
            let parts: Vec<String> = changes
                .iter()
                .map(|c| {
                    let sign = if c.set { '+' } else { '-' };
                    match &c.arg {
                        Some(a) => format!("{sign}{} {}", c.mode as char, d(a)),
                        None => format!("{sign}{}", c.mode as char),
                    }
                })
                .collect();
            format!("Mode {} {}", d(target), parts.join(" "))
        }
        Event::Names { channel } => format!("Names {}", d(channel)),
        Event::Away { source, message } => {
            format!(
                "Away {} {}",
                d(source.nick()),
                message.as_deref().map_or("-".into(), d)
            )
        }
        Event::Account { source, account } => {
            format!(
                "Account {} {}",
                d(source.nick()),
                account.as_deref().map_or("-".into(), d)
            )
        }
        Event::HostChanged { source, user, host } => {
            format!("Host {} {}@{}", d(source.nick()), d(user), d(host))
        }
        Event::Lag(rtt) => format!("Lag {}ms", rtt.as_millis()),
        Event::StsUpgrade { port } => format!("StsUpgrade {port}"),
        Event::StsPolicy { duration } => format!("StsPolicy {}s", duration.as_secs()),
        Event::ServerText(m) => match m.tags.get("label") {
            Some(label) => format!("ServerText {} [{label}]", m.command),
            None => format!("ServerText {}", m.command),
        },
        Event::Error(e) => format!("Error {e}"),
        Event::Disconnected {
            reason,
            requested,
            banned,
            channels,
        } => {
            let mut s = format!("Disconnected {reason}");
            if *requested {
                s.push_str(" (requested)");
            }
            if let Some(why) = banned {
                s.push_str(&format!(" banned={why}"));
            }
            if !channels.is_empty() {
                let list: Vec<String> = channels
                    .iter()
                    .map(|(c, k)| match k {
                        Some(k) => format!("{}:{}", d(c), d(k)),
                        None => d(c),
                    })
                    .collect();
                s.push_str(&format!(" rejoin={}", list.join(",")));
            }
            s
        }
    }
}

fn assert_state(conn: &Connection, spec: &str) -> Result<(), String> {
    let st = conn.state();
    let d = |b: &[u8]| conn.decode(b).into_owned();
    let (what, rest) = spec.split_once(' ').unwrap_or((spec, ""));
    let (arg, value) = rest.split_once(' ').unwrap_or((rest, ""));
    let check = |got: String, want: &str| {
        if got == want {
            Ok(())
        } else {
            Err(format!("{what} {arg}: expected {want:?}, got {got:?}"))
        }
    };
    match what {
        "nick" => check(d(&st.nick), rest),
        "caps" => check(st.caps.iter().cloned().collect::<Vec<_>>().join(" "), rest),
        "closed" => check(conn.is_closed().to_string(), "true"),
        "open" => check(conn.is_closed().to_string(), "false"),
        "nochannel" => check(st.channel(arg.as_bytes()).is_none().to_string(), "true"),
        "topic" => {
            let chan = st
                .channel(arg.as_bytes())
                .ok_or(format!("no channel {arg}"))?;
            check(chan.topic.as_deref().map_or(String::new(), d), value)
        }
        "chanmodes" => {
            let chan = st
                .channel(arg.as_bytes())
                .ok_or(format!("no channel {arg}"))?;
            let modes: Vec<String> = chan
                .modes
                .iter()
                .map(|(m, a)| match a {
                    Some(a) => format!("{}={}", *m as char, d(a)),
                    None => (*m as char).to_string(),
                })
                .collect();
            check(modes.join(" "), value)
        }
        "members" => {
            if st.channel(arg.as_bytes()).is_none() {
                return Err(format!("no channel {arg}"));
            }
            let prefix = st.isupport.prefix();
            let mut got: Vec<String> = st
                .members(arg.as_bytes())
                .into_iter()
                .map(|(u, m)| {
                    let syms: String = m
                        .modes
                        .iter()
                        .filter_map(|&x| prefix.symbol_for_mode(x))
                        .map(char::from)
                        .collect();
                    format!("{syms}{}", d(&u.nick))
                })
                .collect();
            got.sort();
            let mut want: Vec<&str> = value.split_whitespace().collect();
            want.sort();
            check(got.join(" "), &want.join(" "))
        }
        "user" => {
            let u = st.user(arg.as_bytes()).ok_or(format!("no user {arg}"))?;
            let uh = format!(
                "{}@{}",
                u.user.as_deref().map_or("?".into(), d),
                u.host.as_deref().map_or("?".into(), d)
            );
            check(uh, value)
        }
        "account" => {
            let u = st.user(arg.as_bytes()).ok_or(format!("no user {arg}"))?;
            check(u.account.as_deref().map_or("-".into(), d), value)
        }
        // `A: umodes +ix` (ours) and `A: umodes offered ioswx` (the server's).
        "umodes" if arg == "offered" => check(
            st.server_user_modes.iter().map(|&m| m as char).collect(),
            value,
        ),
        "umodes" => check(st.user_mode_string(), arg),
        _ => Err(format!("unknown assertion {what:?}")),
    }
}
