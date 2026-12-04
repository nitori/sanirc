//! Script tests: drive a [`Server`] from fixture scripts and check the exact
//! lines each client receives. Behind the `testing` feature, so module
//! crates (services) can test themselves the same way.
//!
//! Fixture syntax (one directive per line, `#` comments, blank lines ignored):
//!
//! ```text
//! config [k=v …]     start a new server: name=irc.test network=Test
//!                    limits: nicklen, chanlimit, maxlist, modes, targets;
//!                    oper=name:password:mask[,mask…] adds an operator;
//!                    per_ip, per_minute, ipv6_prefix, exempt=ip,cidr,…;
//!                    resolve=<seconds> looks up host names (answered with
//!                    `dns`), registration waiting up to that long;
//!                    cloak=<key> turns cloaking on, umodes=ix sets the modes
//!                    connections start with. With cloaking, a line showing
//!                    a cloaked user's real host to anyone but them or an
//!                    operator fails the script;
//!                    whowas, monitor; admin=location|organisation|email;
//!                    module=<name> adds a module (from the factory given to
//!                    `run_fixtures`); motd=line|line last, taking the rest
//!                    of the line
//! connect <c> <ip> [tls [certfp=<hex>]]  client c connects from ip (over
//!                    TLS, with a client certificate of that fingerprint)
//! register <c> <nick>  NICK + USER (user = nick, realname = nick); the
//!                    welcome burst is checked to be there and discarded
//! <c>: <line>        client c sends a line
//! <c>< <line>        the next line c receives is exactly this
//! <c>~ <line>        skip c's lines up to and including this exact one
//! <c>!               c has nothing more to receive
//! <c>*               discard everything c has received so far
//! dns <c> <name|none>  the host name lookup for c's address answers (it
//!                    must have been asked for)
//! closed <c> [why]   c's connection is gone
//! shutdown <why>     the server shuts down
//! T: +<n>s           advance the clock and run the timers
//! J: run             run the pending jobs, in order, and report their results
//! J!                 no jobs are pending
//! A: closed <c>      c's connection was closed by the server
//! A: open <c>        it was not
//! ```
//!
//! The server's version is `sanircd-test`; the clock starts at Unix time
//! 1800000000 (2027-01-15 08:00:00 UTC), the server's creation time.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

use sanirc_proto::Message;

use crate::ServerConfig;
use crate::module::{Job, Module};
use crate::server::{JobId, Output, Server, SessionId, Time};

/// The servers' creation time and the clock's start, Unix seconds.
pub const START_UNIX: i64 = 1_800_000_000;

/// Makes the module named in `config module=<name>`; `None` if unknown.
pub type ModuleFactory<'a> = &'a dyn Fn(&str) -> Option<Box<dyn Module>>;

/// Run every `*.irc` script in `dir`; panics listing all failures.
pub fn run_fixtures(dir: &Path, make: ModuleFactory) {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "irc"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no fixtures in {}", dir.display());
    let mut failures = Vec::new();
    for path in &paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let script = std::fs::read_to_string(path).unwrap();
        if let Err((line, msg)) = run_script(&script, make) {
            failures.push(format!("{name}:{line}: {msg}"));
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

/// Run one script; on failure, the line number and what went wrong.
pub fn run_script(script: &str, make: ModuleFactory) -> Result<(), (usize, String)> {
    let mut h: Option<Harness> = None;
    for (i, raw) in script.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let fail = |msg: String| (n, msg);
        if let Some(args) = line.strip_prefix("config") {
            h = Some(Harness::new(args, make).map_err(fail)?);
            continue;
        }
        let h = h.as_mut().ok_or_else(|| fail("no config yet".into()))?;
        h.step(line).map_err(fail)?;
    }
    Ok(())
}

/// A server, its clients' received lines, and a fake clock.
pub struct Harness {
    pub server: Server,
    base: Instant,
    elapsed: Duration,
    ids: HashMap<String, SessionId>,
    received: HashMap<SessionId, VecDeque<String>>,
    closed: HashSet<SessionId>,
    jobs: VecDeque<(JobId, Job)>,
    /// Sessions whose host name lookup was asked for and not answered.
    lookups: HashSet<SessionId>,
    /// Real hosts shown to others while cloaked (see `check_leak`).
    leaks: Vec<String>,
    /// Users whose real host was shown on purpose (`-x`) at some point.
    exposed: HashSet<crate::server::UserId>,
    /// The server asked to be shut down (`DIE`), with this reason.
    pub shutdown_requested: Option<String>,
}

impl Harness {
    /// A server configured from `config` arguments (see the module docs).
    pub fn new(args: &str, make: ModuleFactory) -> Result<Self, String> {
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
        let mut modules: Vec<Box<dyn Module>> = Vec::new();
        for kv in args.split_whitespace() {
            let (k, v) = kv.split_once('=').ok_or(format!("bad config {kv:?}"))?;
            let num = || v.parse::<usize>().map_err(|e| format!("{k}: {e}"));
            match k {
                "module" => modules.push(make(v).ok_or(format!("unknown module {v:?}"))?),
                "name" => config.name = v.into(),
                "network" => config.network = v.into(),
                "nicklen" => config.limits.nick_len = num()?,
                "chanlimit" => config.limits.channels_per_client = num()?,
                "maxlist" => config.limits.max_list = num()?,
                "modes" => config.limits.modes_per_command = num()?,
                "targets" => config.limits.max_targets = num()?,
                "per_ip" => config.connections.per_ip = num()?,
                "whowas" => config.limits.whowas = num()?,
                "monitor" => config.limits.monitor = num()?,
                // admin=location|organisation|email (empty parts: not set)
                "admin" => {
                    let mut parts = v.split('|').map(|p| (!p.is_empty()).then(|| p.to_string()));
                    config.admin = crate::config::AdminInfo {
                        location: parts.next().flatten(),
                        organisation: parts.next().flatten(),
                        email: parts.next().flatten(),
                    };
                }
                "per_minute" => config.connections.per_ip_per_minute = num()?,
                // cloak=<key>: cloaking, with the `ip` suffix.
                "cloak" => config.cloak = Some(crate::cloak::Cloaker::new(v, "ip")),
                // umodes=ix: user modes every connection starts with.
                "umodes" => {
                    for letter in v.chars() {
                        match letter {
                            'i' => config.connections.user_modes.invisible = true,
                            'x' => config.connections.user_modes.cloaked = true,
                            _ => return Err(format!("umodes: unknown {letter:?}")),
                        }
                    }
                }
                // resolve=<seconds>: look up host names, with this timeout.
                "resolve" => {
                    config.connections.resolve_hosts = true;
                    config.connections.resolve_timeout = Duration::from_secs(num()? as u64);
                }
                "ipv6_prefix" => {
                    config.connections.ipv6_prefix = v.parse().map_err(|e| format!("{k}: {e}"))?
                }
                "exempt" => {
                    config.connections.exempt = v
                        .split(',')
                        .filter(|m| !m.is_empty())
                        .map(crate::mask::HostMask::parse)
                        .collect::<Result<_, _>>()
                        .map_err(|e| format!("exempt: {e}"))?
                }
                // An operator: name:password:mask[,mask…] (no masks: unusable).
                "oper" => {
                    let mut parts = v.splitn(3, ':');
                    let (Some(name), Some(password), Some(masks)) =
                        (parts.next(), parts.next(), parts.next())
                    else {
                        return Err(format!("oper: name:password:masks, not {v:?}"));
                    };
                    config.opers.push(crate::config::OperConfig {
                        name: name.into(),
                        password_hash: crate::password::hash(
                            password,
                            crate::password::HashCost::Test,
                        ),
                        hosts: masks
                            .split(',')
                            .filter(|m| !m.is_empty())
                            .map(crate::mask::Mask::parse_userhost)
                            .collect::<Result<_, _>>()
                            .map_err(|e| format!("oper: {e}"))?,
                    });
                }
                _ => return Err(format!("unknown config key {k:?}")),
            }
        }
        Ok(Self::with_server(Server::with_modules(config, modules)?))
    }

    /// A harness around a server built elsewhere.
    pub fn with_server(server: Server) -> Self {
        Self {
            server,
            base: Instant::now(),
            elapsed: Duration::ZERO,
            ids: HashMap::new(),
            received: HashMap::new(),
            closed: HashSet::new(),
            jobs: VecDeque::new(),
            lookups: HashSet::new(),
            leaks: Vec::new(),
            exposed: HashSet::new(),
            shutdown_requested: None,
        }
    }

    pub fn now(&self) -> Time {
        Time {
            instant: self.base + self.elapsed,
            unix_ms: START_UNIX * 1000 + self.elapsed.as_millis() as i64,
        }
    }

    fn id(&self, name: &str) -> Result<SessionId, String> {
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
                    self.check_leak(to, &text);
                    self.received.entry(to).or_default().push_back(text);
                }
                Output::Close { session } => {
                    self.closed.insert(session);
                }
                Output::Job { id, job } => self.jobs.push_back((id, job)),
                Output::Log(_) => {}
                Output::Shutdown { reason } => self.shutdown_requested = Some(reason),
                Output::Relax { .. } => {}
                Output::Resolve { session, .. } => {
                    self.lookups.insert(session);
                }
            }
        }
    }

    /// Client `name` sends `line`.
    pub fn send(&mut self, name: &str, line: &str) -> Result<(), String> {
        let id = self.id(name)?;
        let msg = Message::parse(line.as_bytes()).map_err(|e| format!("{line:?}: {e}"))?;
        let now = self.now();
        self.server.message(id, msg, now);
        self.drain();
        Ok(())
    }

    /// The lines client `name` received and nobody checked yet.
    pub fn queue(&mut self, name: &str) -> Result<&mut VecDeque<String>, String> {
        let id = self.id(name)?;
        Ok(self.received.entry(id).or_default())
    }

    /// Run one script directive (anything but `config`).
    pub fn step(&mut self, line: &str) -> Result<(), String> {
        self.step_inner(line)?;
        match self.leaks.drain(..).next() {
            Some(leak) => Err(leak),
            None => Ok(()),
        }
    }

    /// A line to `to` that shows another user's real host or address while
    /// others are meant to see a cloak: noted as a leak (the recipient being
    /// that user or an operator is fine).
    fn check_leak(&mut self, to: SessionId, line: &str) {
        let core = &self.server.core;
        let Some(recipient) = core.sessions.get(&to).map(|s| s.user) else {
            return;
        };
        if core.users[&recipient].oper.is_some() {
            return;
        }
        for u in core.users.values() {
            // Shown on purpose (`-x`) once: public from then on, e.g. in the
            // CHGHOST back to the cloak.
            if u.registered && u.host == u.real_host {
                self.exposed.insert(u.id);
            }
            if u.id == recipient || self.exposed.contains(&u.id) || u.host == u.real_host {
                continue;
            }
            let ip = u.ip.map(crate::user::host_of);
            let shown = [Some(&u.real_host), ip.as_ref()];
            if let Some(secret) = shown
                .into_iter()
                .flatten()
                .find(|s| line.contains(s.as_str()))
            {
                self.leaks.push(format!(
                    "{}'s real host {secret} leaked to session {}: {line}",
                    u.nick(),
                    to.0
                ));
            }
        }
    }

    fn step_inner(&mut self, line: &str) -> Result<(), String> {
        let mut words = line.split_whitespace();
        match words.next().unwrap_or_default() {
            "connect" => {
                let name = words.next().ok_or("connect: name")?;
                let ip = words.next().ok_or("connect: ip")?;
                let id = SessionId(self.ids.len() as u64 + 1);
                self.ids.insert(name.to_string(), id);
                let ip = ip.parse().map_err(|e| format!("{ip}: {e}"))?;
                let now = self.now();
                let tls = words.next() == Some("tls");
                self.server.connected(id, ip, tls, now);
                if let Some(word) = words.next() {
                    let fp = word
                        .strip_prefix("certfp=")
                        .filter(|_| tls)
                        .ok_or_else(|| format!("connect: unexpected {word}"))?;
                    self.server.client_certificate(id, fp.to_string(), now);
                }
                self.drain();
                return Ok(());
            }
            "register" => {
                let name = words.next().ok_or("register: name")?;
                let nick = words.next().ok_or("register: nick")?;
                self.send(name, &format!("NICK {nick}"))?;
                self.send(name, &format!("USER {nick} 0 * :{nick}"))?;
                let q = self.queue(name)?;
                let welcomed = q.iter().any(|l| l.contains(&format!(" 001 {nick} ")));
                if !welcomed {
                    return Err(format!("{name} not registered: {q:?}"));
                }
                q.clear();
                return Ok(());
            }
            "dns" => {
                let name = words.next().ok_or("dns: name")?;
                let answer = words.next().ok_or("dns: name or none")?;
                let id = self.id(name)?;
                if !self.lookups.remove(&id) {
                    return Err(format!("no host name lookup for {name}"));
                }
                let host = (answer != "none").then(|| answer.to_string());
                let now = self.now();
                self.server.resolved(id, host, now);
                self.drain();
                return Ok(());
            }
            "closed" => {
                let name = words.next().ok_or("closed: name")?;
                let reason: Vec<&str> = words.collect();
                let id = self.id(name)?;
                let now = self.now();
                self.server.disconnected(id, &reason.join(" "), now);
                self.drain();
                return Ok(());
            }
            "shutdown" => {
                let reason: Vec<&str> = words.collect();
                self.server.shutdown(&reason.join(" "));
                self.drain();
                return Ok(());
            }
            "T:" => {
                let arg = words.next().ok_or("T: amount")?;
                let secs: u64 = arg
                    .strip_prefix('+')
                    .and_then(|a| a.strip_suffix('s'))
                    .and_then(|a| a.parse().ok())
                    .ok_or(format!("bad time {arg:?}"))?;
                self.elapsed += Duration::from_secs(secs);
                let now = self.now();
                if self
                    .server
                    .next_deadline()
                    .is_some_and(|d| d <= now.instant)
                {
                    self.server.timeout(now);
                    self.drain();
                }
                return Ok(());
            }
            "J:" => {
                let what = words.next().ok_or("J: what")?;
                if what != "run" {
                    return Err(format!("unknown job directive {what:?}"));
                }
                while let Some((id, job)) = self.jobs.pop_front() {
                    let result = job();
                    let now = self.now();
                    self.server.job_done(id, result, now);
                    self.drain();
                }
                return Ok(());
            }
            "J!" => {
                return if self.jobs.is_empty() {
                    Ok(())
                } else {
                    Err(format!("{} jobs pending", self.jobs.len()))
                };
            }
            "A:" => {
                let what = words.next().ok_or("A: what")?;
                let name = words.next().ok_or("A: name")?;
                let id = self.id(name)?;
                let closed = self.closed.contains(&id);
                return match what {
                    "closed" if !closed => Err(format!("{name} is not closed")),
                    "open" if closed => Err(format!("{name} is closed")),
                    "closed" | "open" => Ok(()),
                    _ => Err(format!("unknown assertion {what:?}")),
                };
            }
            _ => {}
        }

        // `<c>: line`, `<c>< line`, `<c>~ line`, `<c>!`, `<c>*`
        let at = line
            .find([':', '<', '~', '!', '*'])
            .ok_or(format!("can't parse {line:?}"))?;
        let (name, rest) = line.split_at(at);
        let (op, arg) = rest.split_at(1);
        let arg = arg.strip_prefix(' ').unwrap_or(arg);
        match op {
            ":" => self.send(name, arg),
            "<" => match self.queue(name)?.pop_front() {
                Some(got) if got == arg => Ok(()),
                Some(got) => Err(format!("{name} expected\n  {arg}\ngot\n  {got}")),
                None => Err(format!("{name} expected\n  {arg}\ngot nothing")),
            },
            "~" => {
                let q = self.queue(name)?;
                while let Some(got) = q.pop_front() {
                    if got == arg {
                        return Ok(());
                    }
                }
                Err(format!("{name} never got\n  {arg}"))
            }
            "!" => {
                let q = self.queue(name)?;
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
                self.queue(name)?.clear();
                Ok(())
            }
            _ => unreachable!(),
        }
    }
}
