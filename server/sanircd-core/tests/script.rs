//! Script tests: drive the `Server` from fixture scripts and check the exact
//! lines each client receives.
//!
//! Fixture syntax (one directive per line, `#` comments, blank lines ignored):
//!
//! ```text
//! config [k=v …]     start a new server: name=irc.test network=Test
//!                    limits: nicklen, chanlimit, maxlist, modes, targets;
//!                    module=test adds the test module (see `TestModule`);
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

use sanircd_core::proto::Message;
use sanircd_core::{
    CapSpec, CommandSpec, Ctx, Job, JobId, JobResult, Module, Output, PseudoUser, Refusal, Server,
    ServerConfig, SessionId, Time, UserId,
};

const START_UNIX: i64 = 1_800_000_000;

/// A module that exercises the module API:
///
/// - pseudo-user `TestServ`; a PRIVMSG to it is answered with a NOTICE
///   ("You said: …"), `account <name>` logs in, `rename <nick>` forces a nick;
/// - capability `test/feature=v1`, which requires `message-tags`;
/// - commands `SHOUT <text>` (answered through a job, upper-cased),
///   `SECRET` (needs `test/feature`) and `EARLY` (allowed before
///   registration);
/// - ISUPPORT token `TESTTOKEN=1`;
/// - refuses joins to `#forbidden` with `477`; voices everyone joining
///   `#auto`; greets every user after registration.
#[derive(Default)]
struct TestModule {
    shouts: HashMap<JobId, UserId>,
}

impl Module for TestModule {
    fn name(&self) -> &str {
        "test"
    }

    fn caps(&self) -> Vec<CapSpec> {
        vec![
            CapSpec::new("test/feature")
                .value("v1")
                .requires("message-tags"),
        ]
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new("SHOUT", 1),
            CommandSpec::new("SECRET", 0).requires_cap("test/feature"),
            CommandSpec::new("EARLY", 0).before_registration(),
        ]
    }

    fn isupport(&self) -> Vec<String> {
        vec!["TESTTOKEN=1".into()]
    }

    fn pseudo_users(&self) -> Vec<PseudoUser> {
        vec![PseudoUser::new("TestServ", "Test service")]
    }

    fn on_command(&mut self, ctx: &mut Ctx, session: SessionId, command: &str, params: &[String]) {
        let user = ctx.session_user(session).expect("session has a user");
        match command {
            "SHOUT" => {
                let text = params[0].clone();
                let job: Job = Box::new(move || Box::new(text.to_uppercase()) as JobResult);
                let id = ctx.spawn(job);
                self.shouts.insert(id, user);
            }
            "SECRET" => ctx.notice("TestServ", user, "The secret is safe."),
            "EARLY" => ctx.send(session, None, "NOTICE", ["*", "early bird"]),
            _ => unreachable!(),
        }
    }

    fn can_join(&mut self, _ctx: &mut Ctx, _user: UserId, channel: &str) -> Result<(), Refusal> {
        if channel.eq_ignore_ascii_case("#forbidden") {
            return Err(Refusal {
                numeric: 477,
                text: "Cannot join channel (test module says no)".into(),
            });
        }
        Ok(())
    }

    fn on_join(&mut self, ctx: &mut Ctx, user: UserId, channel: &str, _created: bool) {
        if channel == "#auto" {
            ctx.set_rank(Some("TestServ"), channel, user, b'v', true);
        }
    }

    fn on_registered(&mut self, ctx: &mut Ctx, user: UserId) {
        ctx.notice("TestServ", user, "Welcome!");
    }

    fn on_pseudo_message(
        &mut self,
        ctx: &mut Ctx,
        from: UserId,
        _session: SessionId,
        _to: UserId,
        text: &str,
        notice: bool,
    ) {
        if notice {
            return;
        }
        match text.split_once(' ') {
            Some(("account", name)) => {
                ctx.set_account(from, Some(name));
                ctx.notice(
                    "TestServ",
                    from,
                    &format!("You are now logged in as {name}."),
                );
            }
            Some(("rename", nick)) => {
                if !ctx.force_nick(from, nick) {
                    ctx.notice("TestServ", from, &format!("Can't rename you to {nick}."));
                }
            }
            _ => ctx.notice("TestServ", from, &format!("You said: {text}")),
        }
    }

    fn on_job_done(&mut self, ctx: &mut Ctx, job: JobId, result: JobResult) {
        let user = self.shouts.remove(&job).expect("our job");
        let text = result.downcast::<String>().expect("a String");
        ctx.notice("TestServ", user, &format!("SHOUT: {text}"));
    }
}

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

/// A module that declares whatever it is given.
struct Declares {
    caps: Vec<CapSpec>,
    commands: Vec<CommandSpec>,
    pseudo: Vec<PseudoUser>,
}

impl Module for Declares {
    fn name(&self) -> &str {
        "declares"
    }

    fn caps(&self) -> Vec<CapSpec> {
        self.caps.clone()
    }

    fn commands(&self) -> Vec<CommandSpec> {
        self.commands.clone()
    }

    fn pseudo_users(&self) -> Vec<PseudoUser> {
        self.pseudo.clone()
    }
}

fn declares(
    caps: Vec<CapSpec>,
    commands: Vec<CommandSpec>,
    pseudo: Vec<PseudoUser>,
) -> Box<dyn Module> {
    Box::new(Declares {
        caps,
        commands,
        pseudo,
    })
}

#[test]
fn conflicting_modules_fail_at_startup() {
    let config = || ServerConfig::new("irc.test", "Test", START_UNIX);
    let err = |modules| {
        Server::with_modules(config(), modules)
            .err()
            .unwrap_or_default()
    };
    assert!(
        err(vec![declares(
            vec![],
            vec![CommandSpec::new("join", 0)],
            vec![]
        )])
        .contains("JOIN exists")
    );
    assert!(
        err(vec![declares(
            vec![CapSpec::new("server-time")],
            vec![],
            vec![]
        )])
        .contains("twice")
    );
    assert!(
        err(vec![declares(
            vec![],
            vec![CommandSpec::new("X", 0).requires_cap("nope")],
            vec![]
        )])
        .contains("unknown capability")
    );
    let pseudo = || vec![PseudoUser::new("Serv", "x")];
    assert!(
        err(vec![
            declares(vec![], vec![], pseudo()),
            declares(vec![], vec![], pseudo())
        ])
        .contains("exists")
    );
    assert!(Server::with_modules(config(), vec![declares(vec![], vec![], pseudo())]).is_ok());
}

#[test]
fn long_cap_ls_is_split_for_302_clients() {
    let caps = (0..40)
        .map(|i| CapSpec::new(format!("example.org/capability-{i:02}")))
        .collect();
    let mut h = Harness::new("").unwrap();
    h.server = Server::with_modules(
        ServerConfig::new("irc.test", "Test", START_UNIX),
        vec![declares(caps, vec![], vec![])],
    )
    .unwrap();
    step(&mut h, "connect a 192.0.2.1").unwrap();
    h.send("a", "CAP LS 302").unwrap();
    let lines: Vec<String> = h.queue("a").unwrap().drain(..).collect();
    assert!(lines.len() >= 3, "{lines:?}");
    let last = lines.len() - 1;
    for (i, line) in lines.iter().enumerate() {
        assert!(line.len() + 2 <= 512, "{line}");
        let continued = line.starts_with(":irc.test CAP * LS * :");
        assert_eq!(continued, i < last, "{line}");
    }
    let all: Vec<&str> = lines
        .iter()
        .flat_map(|l| l.rsplit_once(" :").unwrap().1.split(' '))
        .collect();
    assert_eq!(all.len(), 45);
    // A client that never sent 302: one line, however long.
    step(&mut h, "connect b 192.0.2.2").unwrap();
    h.send("b", "CAP LS").unwrap();
    assert_eq!(h.queue("b").unwrap().len(), 1);
}

type Failure = (usize, String);

struct Harness {
    server: Server,
    base: Instant,
    elapsed: Duration,
    ids: HashMap<String, SessionId>,
    received: HashMap<SessionId, VecDeque<String>>,
    closed: HashSet<SessionId>,
    jobs: VecDeque<(JobId, Job)>,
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
        let mut modules: Vec<Box<dyn Module>> = Vec::new();
        for kv in args.split_whitespace() {
            let (k, v) = kv.split_once('=').ok_or(format!("bad config {kv:?}"))?;
            let num = || v.parse::<usize>().map_err(|e| format!("{k}: {e}"));
            match k {
                "module" if v == "test" => modules.push(Box::new(TestModule::default())),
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
            server: Server::with_modules(config, modules)?,
            base: Instant::now(),
            elapsed: Duration::ZERO,
            ids: HashMap::new(),
            received: HashMap::new(),
            closed: HashSet::new(),
            jobs: VecDeque::new(),
        })
    }

    fn now(&self) -> Time {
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
                    self.received.entry(to).or_default().push_back(text);
                }
                Output::Close { session } => {
                    self.closed.insert(session);
                }
                Output::Job { id, job } => self.jobs.push_back((id, job)),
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
            let id = SessionId(h.ids.len() as u64 + 1);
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
        "J:" => {
            let what = words.next().ok_or("J: what")?;
            if what != "run" {
                return Err(format!("unknown job directive {what:?}"));
            }
            while let Some((id, job)) = h.jobs.pop_front() {
                let result = job();
                let now = h.now();
                h.server.job_done(id, result, now);
                h.drain();
            }
            return Ok(());
        }
        "J!" => {
            return if h.jobs.is_empty() {
                Ok(())
            } else {
                Err(format!("{} jobs pending", h.jobs.len()))
            };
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
