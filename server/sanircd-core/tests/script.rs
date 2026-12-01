//! Script tests for the core (syntax in `sanircd_core::testing`), plus a
//! test module that exercises the module API, and a few plain tests.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use sanircd_core::testing::{Harness, START_UNIX, run_fixtures};
use sanircd_core::{
    BanInfo, CapSpec, ChannelState, CommandSpec, Ctx, Job, JobId, JobResult, Module, PseudoUser,
    Refusal, Server, ServerConfig, SessionId, TopicInfo, UserId,
};

/// A module that exercises the module API:
///
/// - pseudo-user `TestServ`; a PRIVMSG to it is answered with a NOTICE
///   ("You said: …"); `account <name>` logs in, `logout` logs out,
///   `rename <nick>` forces a nick, `remind <seconds> <text>` sets a timer;
/// - capability `test/feature=v1`, which requires `message-tags`;
/// - commands `SHOUT <text>` (answered through a job, upper-cased),
///   `SECRET` (needs `test/feature`), `EARLY` (allowed before
///   registration) and `VHOST <host>` (sets the sender's host, user name
///   `vhost`; `NOTICE … :refused` for an invalid one);
/// - ISUPPORT token `TESTTOKEN=1`;
/// - refuses joins to `#forbidden` with `477`; voices everyone joining
///   `#auto`; greets every user after registration.
#[derive(Default)]
struct TestModule {
    shouts: HashMap<JobId, UserId>,
    reminders: HashMap<u64, (UserId, String)>,
    next_reminder: u64,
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
            CommandSpec::new("VHOST", 1),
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
            "VHOST" => {
                if !ctx.set_userhost(user, "vhost", &params[0]) {
                    ctx.send(session, None, "NOTICE", ["*", "refused"]);
                }
            }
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
            // `rank #chan nick +q`: a rank granted (or taken) by TestServ.
            Some(("rank", rest)) => {
                let parts: Vec<&str> = rest.split(' ').collect();
                if let [chan, nick, change] = parts[..]
                    && let Some(target) = ctx.find_nick(nick)
                {
                    let on = change.starts_with('+');
                    let letter = change.as_bytes().last().copied().unwrap_or(b'?');
                    ctx.set_rank(Some("TestServ"), chan, target, letter, on);
                }
            }
            Some(("remind", rest)) => {
                let (secs, what) = rest.split_once(' ').unwrap_or((rest, ""));
                let secs: u64 = secs.parse().unwrap_or(1);
                let token = self.next_reminder;
                self.next_reminder += 1;
                self.reminders.insert(token, (from, what.to_string()));
                ctx.schedule(Duration::from_secs(secs), token);
            }
            None if text == "logout" => {
                ctx.set_account(from, None);
                ctx.notice("TestServ", from, "You are now logged out.");
            }
            _ => ctx.notice("TestServ", from, &format!("You said: {text}")),
        }
    }

    fn on_job_done(&mut self, ctx: &mut Ctx, job: JobId, result: JobResult) {
        let user = self.shouts.remove(&job).expect("our job");
        let text = result.downcast::<String>().expect("a String");
        ctx.notice("TestServ", user, &format!("SHOUT: {text}"));
    }

    /// `#kept` is "registered": a topic, `+nt` and the key `sesame`.
    fn channel_template(&mut self, _ctx: &mut Ctx, channel: &str) -> Option<ChannelState> {
        channel.eq_ignore_ascii_case("#kept").then(|| ChannelState {
            topic: Some(TopicInfo {
                text: "Kept topic".into(),
                setter: "TestServ".into(),
                set_at: START_UNIX - 100,
            }),
            flags: "nt".into(),
            key: Some("sesame".into()),
            limit: None,
            bans: vec![BanInfo {
                mask: "*!*@192.0.2.66".into(),
                setter: "TestServ".into(),
                set_at: START_UNIX - 100,
            }],
            excepts: Vec::new(),
            invex: Vec::new(),
        })
    }

    fn on_timer(&mut self, ctx: &mut Ctx, token: u64) {
        if let Some((user, what)) = self.reminders.remove(&token) {
            ctx.notice("TestServ", user, &format!("Reminder: {what}"));
        }
    }
}

fn make_module(name: &str) -> Option<Box<dyn Module>> {
    (name == "test").then(|| Box::new(TestModule::default()) as Box<dyn Module>)
}

#[test]
fn fixtures() {
    run_fixtures(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        &make_module,
    );
}

/// The harness's leak guard fails a script when a cloaked user's real
/// address reaches someone else (here: a channel operator typing it into a
/// ban, which the server can't help, but the guard must notice).
#[test]
fn leak_guard_catches_real_hosts() {
    let script = "\
config cloak=fixture-key-fixture-key-fixture-key umodes=ix
connect a 192.0.2.1
register a alice
connect b 192.0.2.2
register b bob
a: JOIN #c
b: JOIN #c
a: MODE #c +b *!*@192.0.2.2
";
    let (line, msg) = sanircd_core::testing::run_script(script, &make_module).expect_err("a leak");
    assert_eq!(line, 8);
    assert!(msg.contains("bob's real host 192.0.2.2 leaked"), "{msg}");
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
    let server = Server::with_modules(
        ServerConfig::new("irc.test", "Test", START_UNIX),
        vec![declares(caps, vec![], vec![])],
    )
    .unwrap();
    let mut h = Harness::with_server(server);
    h.step("connect a 192.0.2.1").unwrap();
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
    assert_eq!(all.len(), 40 + 15); // 15 built-in
    // A client that never sent 302: one line, however long.
    h.step("connect b 192.0.2.2").unwrap();
    h.send("b", "CAP LS").unwrap();
    assert_eq!(h.queue("b").unwrap().len(), 1);
}

#[test]
fn tags_the_encoder_cant_write_are_dropped() {
    let mut h = Harness::with_server(Server::new(ServerConfig::new(
        "irc.test", "Test", START_UNIX,
    )));
    for (c, ip, nick) in [("a", "192.0.2.1", "alice"), ("b", "192.0.2.2", "bob")] {
        h.step(&format!("connect {c} {ip}")).unwrap();
        h.send(c, "CAP REQ message-tags").unwrap();
        h.send(c, &format!("NICK {nick}")).unwrap();
        h.send(c, &format!("USER {nick} 0 * :{nick}")).unwrap();
        h.send(c, "CAP END").unwrap();
        h.queue(c).unwrap().clear();
    }
    // A NUL in a key parses, but could not be written out again.
    h.send("a", "@+bad\0key=1;+ok=2 TAGMSG bob").unwrap();
    let got: Vec<String> = h.queue("b").unwrap().drain(..).collect();
    assert_eq!(
        got,
        ["@msgid=6b49d200-1;+ok=2 :alice!~alice@192.0.2.1 TAGMSG bob"]
    );
}

/// An operator `alice` (password `pw`) on a server whose next reload returns
/// what `next` holds.
fn oper_server(
    reloader: bool,
) -> (
    Harness,
    std::sync::Arc<std::sync::Mutex<Result<sanircd_core::Reload, String>>>,
) {
    use sanircd_core::password::{HashCost, hash};
    use std::sync::{Arc, Mutex};
    let mut config = ServerConfig::new("irc.test", "Test", START_UNIX);
    config.opers.push(sanircd_core::OperConfig {
        name: "admin".into(),
        password_hash: hash("pw", HashCost::Test),
        hosts: vec![sanircd_core::Mask::parse_userhost("*@*").unwrap()],
    });
    let next = Arc::new(Mutex::new(Err("nothing set".to_string())));
    let mut server = Server::new(config);
    if reloader {
        let source = Arc::clone(&next);
        server.set_reloader(
            "test.toml",
            Arc::new(move || source.lock().unwrap().clone()),
        );
    }
    let mut h = Harness::with_server(server);
    h.step("connect a 192.0.2.1").unwrap();
    h.step("register a alice").unwrap();
    h.send("a", "OPER admin pw").unwrap();
    h.step("J: run").unwrap();
    h.queue("a").unwrap().clear();
    (h, next)
}

fn drain(h: &mut Harness, c: &str) -> Vec<String> {
    h.queue(c).unwrap().drain(..).collect()
}

#[test]
fn rehash_applies_or_reports() {
    use sanircd_core::password::{HashCost, hash};
    let (mut h, next) = oper_server(true);
    // A broken file changes nothing.
    *next.lock().unwrap() = Err("test.toml: line 3: unknown field `nmae`".into());
    h.send("a", "REHASH").unwrap();
    assert_eq!(
        drain(&mut h, "a"),
        [":irc.test 382 alice test.toml :Rehashing"]
    );
    h.step("J: run").unwrap();
    assert_eq!(
        drain(&mut h, "a"),
        [
            ":irc.test NOTICE alice :*** Notice -- Rehash by alice failed, nothing changed: test.toml: line 3: unknown field `nmae`"
        ]
    );
    // A good one: new MOTD and operators; what needs a restart is listed.
    let admin = h_admin();
    *next.lock().unwrap() = Ok(sanircd_core::Reload {
        motd: vec!["Fresh MOTD".into()],
        limits: sanircd_core::Limits::default(),
        opers: vec![
            admin,
            sanircd_core::OperConfig {
                name: "second".into(),
                password_hash: hash("pw2", HashCost::Test),
                hosts: vec![sanircd_core::Mask::parse_userhost("*@*").unwrap()],
            },
        ],
        connections: Default::default(),
        admin: Default::default(),
        restart_needed: vec!["listen".into(), "tls".into()],
    });
    h.send("a", "REHASH").unwrap();
    h.step("J: run").unwrap();
    assert_eq!(
        drain(&mut h, "a")[1],
        ":irc.test NOTICE alice :*** Notice -- Configuration reloaded by alice; these changes need a restart: listen, tls"
    );
    h.send("a", "MOTD").unwrap();
    assert!(drain(&mut h, "a").contains(&":irc.test 372 alice :- Fresh MOTD".to_string()));
    h.step("connect b 192.0.2.2").unwrap();
    h.step("register b bob").unwrap();
    h.send("b", "OPER second pw2").unwrap();
    h.step("J: run").unwrap();
    assert!(
        drain(&mut h, "b").contains(&":irc.test 381 bob :You are now an IRC operator".to_string())
    );
}

/// The test operator entry, as configured by `oper_server`.
fn h_admin() -> sanircd_core::OperConfig {
    sanircd_core::OperConfig {
        name: "admin".into(),
        password_hash: sanircd_core::password::hash("pw", sanircd_core::password::HashCost::Test),
        hosts: vec![sanircd_core::Mask::parse_userhost("*@*").unwrap()],
    }
}

#[test]
fn rehash_without_a_config_file() {
    let (mut h, _) = oper_server(false);
    h.send("a", "REHASH").unwrap();
    assert_eq!(
        drain(&mut h, "a"),
        [":irc.test NOTICE alice :*** Notice -- Can't rehash: no configuration file to read"]
    );
    h.step("J!").unwrap();
}

#[test]
fn die_asks_the_driver_to_shut_down() {
    let (mut h, _) = oper_server(true);
    h.send("a", "DIE :maintenance").unwrap();
    assert_eq!(
        drain(&mut h, "a"),
        [
            ":irc.test NOTICE alice :*** Notice -- alice (~alice@192.0.2.1) is shutting the server down (maintenance)"
        ]
    );
    assert_eq!(h.shutdown_requested.as_deref(), Some("maintenance"));
}

#[test]
fn kline_changes_are_saved_or_reported() {
    use sanircd_core::password::{HashCost, hash};
    use sanircd_core::{BanChange, Mask, OperConfig};
    use std::sync::{Arc, Mutex};
    let mut config = ServerConfig::new("irc.test", "Test", START_UNIX);
    config.opers.push(OperConfig {
        name: "admin".into(),
        password_hash: hash("pw", HashCost::Test),
        hosts: vec![Mask::parse_userhost("*@*").unwrap()],
    });
    let mut server = Server::new(config);
    let saved = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&saved);
    server.set_bans(
        Vec::new(),
        Arc::new(move |change| {
            let entry = match change {
                BanChange::Add(k) => format!("add {} ({})", k.mask.userhost(), k.reason),
                BanChange::Remove(mask) => format!("remove {mask}"),
            };
            let fail = entry.contains("fail");
            log.lock().unwrap().push(entry);
            if fail {
                Err("disk full".into())
            } else {
                Ok(())
            }
        }),
    );
    let mut h = Harness::with_server(server);
    h.step("connect a 192.0.2.1").unwrap();
    h.step("register a alice").unwrap();
    h.send("a", "OPER admin pw").unwrap();
    h.step("J: run").unwrap();
    h.send("a", "KLINE *@198.51.100.* :spam").unwrap();
    h.send("a", "UNKLINE *@198.51.100.0/24").unwrap();
    h.send("a", "KLINE *@fail.example :x").unwrap();
    h.step("J: run").unwrap();
    assert_eq!(
        *saved.lock().unwrap(),
        [
            "add *@198.51.100.0/24 (spam)",
            "remove *@198.51.100.0/24",
            "add *@fail.example (x)"
        ]
    );
    let lines = drain(&mut h, "a");
    assert_eq!(
        lines.last().unwrap(),
        ":irc.test NOTICE alice :*** Notice -- Couldn't save the K-line on *@fail.example: disk full; it only lasts until a restart"
    );
}
