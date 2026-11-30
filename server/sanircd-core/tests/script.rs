//! Script tests: drive the `Server` from fixture scripts and check the exact
//! lines each client receives.
//!
//! Fixture syntax (one directive per line, `#` comments, blank lines ignored):
//!
//! ```text
//! config [k=v …]     start a new server: name=irc.test network=Test
//!                    limits: nicklen, chanlimit, maxlist, modes, targets;
//!                    motd=line|line last, taking the rest of the line
//! connect <c> <ip>   client c connects from ip
//! register <c> <nick>  NICK + USER (user = nick, realname = nick); the
//!                    welcome burst is checked to be there and discarded
//! <c>: <line>        client c sends a line
//! <c>< <line>        the next line c receives is exactly this
//! <c>!               c has nothing more to receive
//! <c>*               discard everything c has received so far
//! closed <c> [why]   c's connection is gone
//! shutdown <why>     the server shuts down
//! T: +<n>s           advance the clock and run the timers
//! A: closed <c>      c's connection was closed by the server
//! A: open <c>        it was not
//! ```
//!
//! The server's version is `sanircd-test`; the clock starts at Unix time
//! 1800000000 (2027-01-15 08:00:00 UTC), the server's creation time.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

use sanircd_core::proto::Message;
use sanircd_core::{ClientId, Output, Server, ServerConfig, Time};

const START_UNIX: i64 = 1_800_000_000;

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
    server: Server,
    base: Instant,
    elapsed: Duration,
    ids: HashMap<String, ClientId>,
    received: HashMap<ClientId, VecDeque<String>>,
    closed: HashSet<ClientId>,
}

impl Harness {
    fn new(args: &str) -> Result<Self, String> {
        let mut config = ServerConfig::new("irc.test", "Test", START_UNIX);
        config.version = "sanircd-test".into();
        // `motd=` takes the rest of the line, spaces included.
        let args = match args.split_once("motd=") {
            Some((before, motd)) => {
                config.motd = motd.split('|').map(String::from).collect();
                before
            }
            None => args,
        };
        for kv in args.split_whitespace() {
            let (k, v) = kv.split_once('=').ok_or(format!("bad config {kv:?}"))?;
            let num = || v.parse::<usize>().map_err(|e| format!("{k}: {e}"));
            match k {
                "name" => config.name = v.into(),
                "network" => config.network = v.into(),
                "nicklen" => config.limits.nick_len = num()?,
                "chanlimit" => config.limits.channels_per_client = num()?,
                "maxlist" => config.limits.max_list = num()?,
                "modes" => config.limits.modes_per_command = num()?,
                "targets" => config.limits.max_targets = num()?,
                _ => return Err(format!("unknown config key {k:?}")),
            }
        }
        Ok(Self {
            server: Server::new(config),
            base: Instant::now(),
            elapsed: Duration::ZERO,
            ids: HashMap::new(),
            received: HashMap::new(),
            closed: HashSet::new(),
        })
    }

    fn now(&self) -> Time {
        Time {
            instant: self.base + self.elapsed,
            unix: START_UNIX + self.elapsed.as_secs() as i64,
        }
    }

    fn id(&self, name: &str) -> Result<ClientId, String> {
        self.ids
            .get(name)
            .copied()
            .ok_or(format!("unknown client {name:?}"))
    }

    fn drain(&mut self) {
        while let Some(out) = self.server.poll_output() {
            match out {
                Output::Send { to, line } => {
                    let text = String::from_utf8(line.to_vec()).expect("UTF-8 out");
                    let text = text.strip_suffix("\r\n").expect("CRLF").to_string();
                    self.received.entry(to).or_default().push_back(text);
                }
                Output::Close { client } => {
                    self.closed.insert(client);
                }
                Output::Log(_) => {}
            }
        }
    }

    fn send(&mut self, name: &str, line: &str) -> Result<(), String> {
        let id = self.id(name)?;
        let msg = Message::parse(line.as_bytes()).map_err(|e| format!("{line:?}: {e}"))?;
        let now = self.now();
        self.server.message(id, msg, now);
        self.drain();
        Ok(())
    }

    fn queue(&mut self, name: &str) -> Result<&mut VecDeque<String>, String> {
        let id = self.id(name)?;
        Ok(self.received.entry(id).or_default())
    }
}

fn run(script: &str) -> Result<(), Failure> {
    let mut h: Option<Harness> = None;
    for (i, raw) in script.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let fail = |msg: String| (n, msg);
        if let Some(args) = line.strip_prefix("config") {
            h = Some(Harness::new(args).map_err(fail)?);
            continue;
        }
        let h = h.as_mut().ok_or_else(|| fail("no config yet".into()))?;
        step(h, line).map_err(fail)?;
    }
    Ok(())
}

fn step(h: &mut Harness, line: &str) -> Result<(), String> {
    let mut words = line.split_whitespace();
    match words.next().unwrap_or_default() {
        "connect" => {
            let name = words.next().ok_or("connect: name")?;
            let ip = words.next().ok_or("connect: ip")?;
            let id = ClientId(h.ids.len() as u64 + 1);
            h.ids.insert(name.to_string(), id);
            let ip = ip.parse().map_err(|e| format!("{ip}: {e}"))?;
            let now = h.now();
            h.server.connected(id, ip, now);
            h.drain();
            return Ok(());
        }
        "register" => {
            let name = words.next().ok_or("register: name")?;
            let nick = words.next().ok_or("register: nick")?;
            h.send(name, &format!("NICK {nick}"))?;
            h.send(name, &format!("USER {nick} 0 * :{nick}"))?;
            let q = h.queue(name)?;
            let welcomed = q.iter().any(|l| l.contains(&format!(" 001 {nick} ")));
            if !welcomed {
                return Err(format!("{name} not registered: {q:?}"));
            }
            q.clear();
            return Ok(());
        }
        "closed" => {
            let name = words.next().ok_or("closed: name")?;
            let reason: Vec<&str> = words.collect();
            let id = h.id(name)?;
            let now = h.now();
            h.server.disconnected(id, &reason.join(" "), now);
            h.drain();
            return Ok(());
        }
        "shutdown" => {
            let reason: Vec<&str> = words.collect();
            h.server.shutdown(&reason.join(" "));
            h.drain();
            return Ok(());
        }
        "T:" => {
            let arg = words.next().ok_or("T: amount")?;
            let secs: u64 = arg
                .strip_prefix('+')
                .and_then(|a| a.strip_suffix('s'))
                .and_then(|a| a.parse().ok())
                .ok_or(format!("bad time {arg:?}"))?;
            h.elapsed += Duration::from_secs(secs);
            let now = h.now();
            if h.server.next_deadline().is_some_and(|d| d <= now.instant) {
                h.server.timeout(now);
                h.drain();
            }
            return Ok(());
        }
        "A:" => {
            let what = words.next().ok_or("A: what")?;
            let name = words.next().ok_or("A: name")?;
            let id = h.id(name)?;
            let closed = h.closed.contains(&id);
            return match what {
                "closed" if !closed => Err(format!("{name} is not closed")),
                "open" if closed => Err(format!("{name} is closed")),
                "closed" | "open" => Ok(()),
                _ => Err(format!("unknown assertion {what:?}")),
            };
        }
        _ => {}
    }

    // `<c>: line`, `<c>< line`, `<c>!`, `<c>*`
    let at = line
        .find([':', '<', '!', '*'])
        .ok_or(format!("can't parse {line:?}"))?;
    let (name, rest) = line.split_at(at);
    let (op, arg) = rest.split_at(1);
    let arg = arg.strip_prefix(' ').unwrap_or(arg);
    match op {
        ":" => h.send(name, arg),
        "<" => match h.queue(name)?.pop_front() {
            Some(got) if got == arg => Ok(()),
            Some(got) => Err(format!("{name} expected\n  {arg}\ngot\n  {got}")),
            None => Err(format!("{name} expected\n  {arg}\ngot nothing")),
        },
        "!" => {
            let q = h.queue(name)?;
            if q.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "{name} has unexpected lines:\n  {}",
                    Vec::from(q.clone()).join("\n  ")
                ))
            }
        }
        "*" => {
            h.queue(name)?.clear();
            Ok(())
        }
        _ => unreachable!(),
    }
}
