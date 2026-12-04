//! The server: inputs in, outputs out, with modules plugged in.

use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use sanirc_proto::numeric::*;
use sanirc_proto::{Command, Message, Tags};

use crate::caps::CapId;
use crate::commands;
use crate::config::ServerConfig;
use crate::core::{Core, JobOwner, key};
use crate::module::{ChannelState, Ctx, HookCall, Job, JobResult, Module, Refusal};
use crate::session::Session;
use crate::user::host_of;

/// A connection, numbered by the driver; unique for the server's lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

/// A user, numbered by the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UserId(pub(crate) u64);

/// A job, numbered by the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub u64);

/// The current time, an input like everything else.
#[derive(Clone, Copy, Debug)]
pub struct Time {
    /// Monotonic, for timers.
    pub instant: Instant,
    /// Wall clock in Unix milliseconds, for `server-time`, topic and
    /// creation times.
    pub unix_ms: i64,
}

impl Time {
    /// Wall clock in Unix seconds.
    pub fn unix(&self) -> i64 {
        self.unix_ms.div_euclid(1000)
    }
}

pub enum Output {
    /// One encoded line, CRLF included. Recipients with the same relevant
    /// capabilities share the bytes.
    Send { to: SessionId, line: Arc<[u8]> },
    /// Close the connection once the lines before this are written.
    Close { session: SessionId },
    /// Something worth a line in the server log.
    Log(String),
    /// Run this outside the core and report the result with
    /// [`Server::job_done`].
    Job { id: JobId, job: Job },
    /// An operator asked the server to stop (`DIE`): shut down as for a
    /// signal.
    Shutdown { reason: String },
    /// The session's user became an operator: give the connection a looser
    /// flood limit.
    Relax { session: SessionId },
    /// Look up the host name of `ip` (reverse DNS, confirmed by a forward
    /// lookup) and report it with [`Server::resolved`]. Registration waits
    /// for it, up to `resolve_timeout`.
    Resolve { session: SessionId, ip: IpAddr },
}

impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Output::Send { to, line } => f
                .debug_struct("Send")
                .field("to", to)
                .field("line", &String::from_utf8_lossy(line))
                .finish(),
            Output::Close { session } => f.debug_struct("Close").field("session", session).finish(),
            Output::Log(text) => f.debug_tuple("Log").field(text).finish(),
            Output::Job { id, .. } => f.debug_struct("Job").field("id", id).finish(),
            Output::Shutdown { reason } => {
                f.debug_struct("Shutdown").field("reason", reason).finish()
            }
            Output::Relax { session } => f.debug_struct("Relax").field("session", session).finish(),
            Output::Resolve { session, ip } => f
                .debug_struct("Resolve")
                .field("session", session)
                .field("ip", ip)
                .finish(),
        }
    }
}

type CoreHandler = fn(&mut Server, SessionId, &[String]);

#[derive(Clone, Copy)]
enum Handler {
    Core(CoreHandler),
    Module(usize),
}

struct CommandEntry {
    min_params: usize,
    before_registration: bool,
    requires_cap: Option<CapId>,
    /// Operators only (`481` for others, before anything else is checked).
    oper: bool,
    /// The syntax, for HELP and `461`.
    usage: Option<String>,
    handler: Handler,
}

pub struct Server {
    pub(crate) core: Core,
    modules: Vec<Box<dyn Module>>,
    commands: HashMap<String, CommandEntry>,
}

impl Server {
    /// A server without modules.
    pub fn new(config: ServerConfig) -> Self {
        Self::with_modules(config, Vec::new()).expect("the core alone is consistent")
    }

    /// A server with modules. Fails if two declare the same command,
    /// capability or pseudo-user nick.
    pub fn with_modules(
        config: ServerConfig,
        modules: Vec<Box<dyn Module>>,
    ) -> Result<Self, String> {
        let mut core = Core::new(config);
        let mut commands = HashMap::new();
        for &(name, min_params, before_registration, requires_cap, handler) in
            commands::CORE_COMMANDS
        {
            commands.insert(
                name.to_string(),
                CommandEntry {
                    min_params,
                    before_registration,
                    requires_cap,
                    oper: commands::help_entry(name).is_some_and(|(_, oper)| oper),
                    usage: commands::help_entry(name).map(|(usage, _)| usage.to_string()),
                    handler: Handler::Core(handler),
                },
            );
        }
        for m in &modules {
            for cap in m.caps() {
                core.caps
                    .register(cap)
                    .map_err(|e| format!("{}: {e}", m.name()))?;
            }
        }
        for (i, m) in modules.iter().enumerate() {
            for spec in m.commands() {
                let requires_cap = match &spec.requires_cap {
                    Some(name) => Some(core.caps.find(name).ok_or_else(|| {
                        format!(
                            "{}: {} requires unknown capability {name:?}",
                            m.name(),
                            spec.name
                        )
                    })?),
                    None => None,
                };
                if commands.contains_key(&spec.name) {
                    return Err(format!(
                        "{}: command {} exists already",
                        m.name(),
                        spec.name
                    ));
                }
                commands.insert(
                    spec.name.clone(),
                    CommandEntry {
                        min_params: spec.min_params,
                        before_registration: spec.before_registration,
                        requires_cap,
                        oper: false,
                        usage: spec.usage.clone(),
                        handler: Handler::Module(i),
                    },
                );
            }
            core.module_isupport.extend(m.isupport());
            for p in m.pseudo_users() {
                if core.find_nick(&p.nick).is_some() {
                    return Err(format!(
                        "{}: pseudo-user {} exists already",
                        m.name(),
                        p.nick
                    ));
                }
                let host = format!("services.{}", core.config.name);
                let id = core.new_user(host);
                let u = core.user_mut(id);
                u.nick = Some(p.nick.clone());
                u.user = Some(p.user);
                u.realname = p.realname;
                u.pseudo = Some(i);
                core.mark_registered(id);
                core.user_mut(id).signon = core.config.created_unix;
                core.nicks.insert(key(&p.nick), id);
            }
        }
        Ok(Self {
            core,
            modules,
            commands,
        })
    }

    pub fn config(&self) -> &ServerConfig {
        &self.core.config
    }

    /// How `REHASH` reads the configuration again. Without one, REHASH
    /// can't reload anything.
    /// `file`: the configuration file's name, as `382` shows it.
    pub fn set_reloader(&mut self, file: impl Into<String>, reloader: crate::config::Reloader) {
        self.core.reloader = Some((file.into(), reloader));
    }

    /// The commands modules added that `session` may use (for HELP), with
    /// their syntax, sorted.
    pub(crate) fn module_commands(&self, session: SessionId) -> Vec<(String, Option<String>)> {
        let caps = self.core.session(session).caps;
        let mut names: Vec<(String, Option<String>)> = self
            .commands
            .iter()
            .filter(|(_, e)| matches!(e.handler, Handler::Module(_)))
            .filter(|(_, e)| e.requires_cap.is_none_or(|c| caps.has(c)))
            .map(|(name, e)| (name.clone(), e.usage.clone()))
            .collect();
        names.sort();
        names
    }

    /// The K-lines saved so far, and where changes go.
    pub fn set_bans(&mut self, klines: Vec<crate::config::Kline>, store: crate::config::BanStore) {
        self.core.klines = klines;
        self.core.ban_store = Some(store);
    }

    /// Reload the configuration as `REHASH` does, e.g. on SIGHUP.
    pub fn rehash(&mut self, now: Time) {
        self.core.now = now;
        commands::start_rehash(&mut self.core, None);
    }

    /// A new connection from `ip`, over TLS or not.
    pub fn connected(&mut self, id: SessionId, ip: IpAddr, tls: bool, now: Time) {
        self.core.now = now;
        let user = self.core.new_user(host_of(ip));
        // The connect modes apply from the very start, and the cloak with
        // them: the real host is never what others see first.
        let modes = self.core.config.connections.user_modes;
        let cloaking = self.core.config.cloak.is_some();
        let u = self.core.user_mut(user);
        u.sessions.push(id);
        u.ip = Some(ip);
        u.invisible = modes.invisible;
        u.cloaked = modes.cloaked && cloaking;
        self.core.refresh_host(user);
        let mut session = Session::new(id, user, ip, tls, now.instant);
        let limits = &self.core.config.connections;
        session.exempt = limits.exempt.iter().any(|e| e.matches(&ip.to_string()));
        let refusal = if session.exempt {
            None
        } else {
            self.count_connection(&mut session, now)
        };
        self.core.sessions.insert(id, session);
        if let Some(reason) = refusal {
            self.core.log(format!("{ip}: refused: {reason}"));
            self.core.remove_session(id, reason, Some(reason));
        } else if self.core.config.connections.resolve_hosts {
            self.core.session_mut(id).dns_pending = true;
            self.core.notice_to(id, "*** Looking up your hostname...");
            self.core.out.push_back(Output::Resolve { session: id, ip });
        }
    }

    /// The TLS handshake of a session finished with a client certificate:
    /// its fingerprint (SHA-256, lowercase hex). Comes before its first line.
    pub fn client_certificate(&mut self, id: SessionId, fingerprint: String, now: Time) {
        self.core.now = now;
        if let Some(session) = self.core.sessions.get_mut(&id) {
            session.certfp = Some(fingerprint);
        }
    }

    /// The host name lookup for a session finished: `None` when there is no
    /// name, or it doesn't point back to the address. Ignored once
    /// registration stopped waiting for it.
    pub fn resolved(&mut self, id: SessionId, name: Option<String>, now: Time) {
        self.core.now = now;
        let Some(session) = self.core.sessions.get_mut(&id) else {
            return;
        };
        if !session.dns_pending {
            return;
        }
        session.dns_pending = false;
        let uid = session.user;
        match name.as_deref().and_then(crate::names::host_name) {
            Some(host) => {
                self.core.user_mut(uid).real_host = host;
                self.core.refresh_host(uid);
                self.core.notice_to(id, "*** Found your hostname");
            }
            None => self
                .core
                .notice_to(id, "*** Couldn't look up your hostname"),
        }
        commands::try_register(self, id);
        self.run_hooks();
    }

    /// Count a new connection against its address's limits; the reason if
    /// it is refused.
    fn count_connection(&mut self, session: &mut Session, now: Time) -> Option<&'static str> {
        let ip = session.ip;
        let limits = &self.core.config.connections;
        // Per address; IPv6 per network.
        let key = match ip {
            IpAddr::V4(_) => ip,
            IpAddr::V6(_) => crate::mask::network(ip, limits.ipv6_prefix),
        };
        let (per_ip, per_minute) = (limits.per_ip, limits.per_ip_per_minute);
        let addr = self.core.addresses.entry(key).or_default();
        while addr
            .recent
            .front()
            .is_some_and(|&t| now.instant.duration_since(t) >= std::time::Duration::from_secs(60))
        {
            addr.recent.pop_front();
        }
        if addr.open >= per_ip {
            Some("Too many connections from your address")
        } else if addr.recent.len() >= per_minute {
            Some("Connecting too fast; try again in a minute")
        } else {
            addr.open += 1;
            addr.recent.push_back(now.instant);
            session.counted = Some(key);
            None
        }
    }

    /// A message from a session. The driver has checked it is valid UTF-8
    /// and within the length limits.
    pub fn message(&mut self, id: SessionId, msg: Message, now: Time) {
        if self.touch(id, now) {
            let label = self.core.label_of(id, &msg);
            let (start, first_job) = (self.core.out.len(), self.core.next_job_id());
            self.dispatch(id, &msg);
            self.run_hooks();
            if let Some(label) = label {
                self.core.finish_label(label, start, first_job);
            }
        }
    }

    /// A line that was too long (`417`); it was not processed.
    pub fn input_too_long(&mut self, id: SessionId, now: Time) {
        if self.touch(id, now) {
            self.core
                .numeric(id, ERR_INPUTTOOLONG, ["Input line was too long"]);
        }
    }

    /// A line whose command could not be parsed (`421`).
    pub fn unknown_command(&mut self, id: SessionId, token: &str, now: Time) {
        if self.touch(id, now) {
            commands::unknown(&mut self.core, id, token);
        }
    }

    /// The connection is gone (closed by the client, an error, or the driver).
    pub fn disconnected(&mut self, id: SessionId, reason: &str, now: Time) {
        self.core.now = now;
        self.core.remove_session(id, reason, None);
        self.run_hooks();
    }

    /// A job finished; its result goes to the module that started it.
    pub fn job_done(&mut self, id: JobId, result: JobResult, now: Time) {
        self.core.now = now;
        let label = self.core.take_job_label(id);
        let Some(owner) = self.core.jobs.remove(&id) else {
            return;
        };
        let (start, first_job) = (self.core.out.len(), self.core.next_job_id());
        match owner {
            JobOwner::Module(module) => {
                let mut ctx = Ctx::new(&mut self.core, module);
                self.modules[module].on_job_done(&mut ctx, id, result);
            }
            JobOwner::Core(job) => commands::core_job_done(self, job, result),
        }
        self.run_hooks();
        if let Some(label) = label {
            self.core.finish_label(label, start, first_job);
        }
    }

    /// Registration and ping timeouts; call at [`next_deadline`](Self::next_deadline).
    pub fn timeout(&mut self, now: Time) {
        self.core.now = now;
        let limits = &self.core.config.limits;
        let resolve_timeout = self.core.config.connections.resolve_timeout;
        let mut expired = Vec::new();
        let mut ping = Vec::new();
        let mut unresolved = Vec::new();
        for s in self.core.sessions.values() {
            let registered = self.core.users[&s.user].registered;
            if !registered {
                if s.dns_pending && now.instant >= s.connected_at + resolve_timeout {
                    unresolved.push(s.id);
                }
                if now.instant >= s.connected_at + limits.registration_timeout {
                    expired.push((s.id, "Registration timed out".to_string()));
                }
            } else if let Some(sent) = s.ping_sent {
                if now.instant >= sent + limits.ping_timeout {
                    let secs = (now.instant - s.last_recv).as_secs();
                    expired.push((s.id, format!("Ping timeout: {secs} seconds")));
                }
            } else if now.instant >= s.last_recv + limits.ping_interval {
                ping.push(s.id);
            }
        }
        // Sessions are stored unordered: act in a stable order.
        ping.sort_unstable();
        expired.sort_unstable();
        unresolved.sort_unstable();
        for id in ping {
            let name = self.core.config.name.clone();
            self.core.reply(id, None, "PING", [name.as_str()]);
            self.core.session_mut(id).ping_sent = Some(now.instant);
        }
        for (id, reason) in expired {
            self.core.remove_session(id, &reason, Some(&reason));
        }
        // The lookup took too long: go on with the address.
        for id in unresolved {
            self.resolved(id, None, now);
        }
        // Forget addresses with nothing open and no recent connects.
        let minute = std::time::Duration::from_secs(60);
        self.core.addresses.retain(|_, a| {
            a.open > 0
                || a.recent
                    .back()
                    .is_some_and(|&t| now.instant.duration_since(t) < minute)
        });
        self.run_hooks();
        while let Some((module, token)) = self.core.pop_due_timer(now.instant) {
            let mut ctx = Ctx::new(&mut self.core, module);
            self.modules[module].on_timer(&mut ctx, token);
            self.run_hooks();
        }
    }

    /// When [`timeout`](Self::timeout) next has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        let limits = &self.core.config.limits;
        let resolve_timeout = self.core.config.connections.resolve_timeout;
        let sessions = self.core.sessions.values().map(|s| {
            if !self.core.users[&s.user].registered {
                let gone = s.connected_at + limits.registration_timeout;
                if s.dns_pending {
                    gone.min(s.connected_at + resolve_timeout)
                } else {
                    gone
                }
            } else if let Some(sent) = s.ping_sent {
                sent + limits.ping_timeout
            } else {
                s.last_recv + limits.ping_interval
            }
        });
        sessions.chain(self.core.next_timer()).min()
    }

    /// Close every connection with `ERROR :<reason>`.
    pub fn shutdown(&mut self, reason: &str) {
        let mut ids: Vec<SessionId> = self.core.sessions.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            self.core.error(id, reason);
            self.core.out.push_back(Output::Close { session: id });
        }
        self.core.sessions.clear();
        self.core.addresses.clear();
        let pseudo: Vec<_> = self
            .core
            .users
            .iter()
            .filter(|(_, u)| u.pseudo.is_some())
            .map(|(id, _)| *id)
            .collect();
        self.core.users.retain(|_, u| u.pseudo.is_some());
        self.core.nicks.retain(|_, id| pseudo.contains(id));
        self.core.channels.clear();
        self.core.hooks.clear();
    }

    pub fn poll_output(&mut self) -> Option<Output> {
        self.core.out.pop_front()
    }

    // ---- internals ----

    /// Note activity on a session; false when it is unknown.
    fn touch(&mut self, id: SessionId, now: Time) -> bool {
        self.core.now = now;
        let Some(s) = self.core.sessions.get_mut(&id) else {
            return false;
        };
        s.last_recv = now.instant;
        s.ping_sent = None;
        true
    }

    fn dispatch(&mut self, id: SessionId, msg: &Message) {
        let verb = match &msg.command {
            Command::Verb(v) => v.as_str(),
            Command::Numeric(n) => {
                return commands::unknown(&mut self.core, id, &format!("{n:03}"));
            }
        };
        let Some(entry) = self.commands.get(verb) else {
            return commands::unknown(&mut self.core, id, verb);
        };
        if entry
            .requires_cap
            .is_some_and(|cap| !self.core.session(id).caps.has(cap))
        {
            return commands::unknown(&mut self.core, id, verb);
        }
        if !entry.before_registration && !self.core.user_of(id).registered {
            self.core
                .numeric(id, ERR_NOTREGISTERED, ["You have not registered"]);
            return;
        }
        // Before the parameters: the syntax is only for those who may use it.
        if entry.oper && self.core.user_of(id).oper.is_none() {
            self.core.numeric(
                id,
                ERR_NOPRIVILEGES,
                ["Permission Denied- You're not an IRC operator"],
            );
            return;
        }
        // The driver only passes valid UTF-8 on.
        let params: Vec<String> = msg
            .params
            .iter()
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect();
        if params.len() < entry.min_params {
            // With the syntax, when the line has room for it.
            let mut text = "Not enough parameters".to_string();
            if let Some(usage) = &entry.usage {
                let full = format!("{text}; usage: {usage}");
                let overhead =
                    self.core.config.name.len() + self.core.user_of(id).nick().len() + 16;
                if overhead + verb.len() + full.len() <= crate::reply::MAX_LINE {
                    text = full;
                }
            }
            self.core
                .numeric(id, ERR_NEEDMOREPARAMS, [verb, text.as_str()]);
            return;
        }
        // Client-only tags, for the commands that relay them. Keys the
        // encoder can't write (a NUL) are dropped.
        self.core.input_tags = msg
            .tags
            .iter()
            .filter(|t| t.is_client_tag() && sanirc_proto::tags::valid_key(&t.key))
            .cloned()
            .collect();
        match entry.handler {
            Handler::Core(handler) => handler(self, id, &params),
            Handler::Module(m) => {
                let mut ctx = Ctx::new(&mut self.core, m);
                self.modules[m].on_command(&mut ctx, id, verb, &params);
            }
        }
        self.core.input_tags = Tags::new();
    }

    /// Ask every module whether `user` may join `channel`.
    pub(crate) fn can_join(&mut self, user: UserId, channel: &str) -> Result<(), Refusal> {
        for (i, m) in self.modules.iter_mut().enumerate() {
            let mut ctx = Ctx::new(&mut self.core, i);
            m.can_join(&mut ctx, user, channel)?;
        }
        Ok(())
    }

    /// Ask the modules for a channel's saved state before a JOIN creates
    /// it; the first answer wins.
    pub(crate) fn channel_template(&mut self, channel: &str) -> Option<ChannelState> {
        for (i, m) in self.modules.iter_mut().enumerate() {
            let mut ctx = Ctx::new(&mut self.core, i);
            if let Some(state) = m.channel_template(&mut ctx, channel) {
                return Some(state);
            }
        }
        None
    }

    /// Tell every module that `CAP END` arrived.
    pub(crate) fn notify_cap_end(&mut self, session: SessionId) {
        for (i, m) in self.modules.iter_mut().enumerate() {
            let mut ctx = Ctx::new(&mut self.core, i);
            m.on_cap_end(&mut ctx, session);
        }
    }

    /// Deliver queued notifications to modules, including those the
    /// modules cause themselves, until none are left.
    fn run_hooks(&mut self) {
        while let Some(call) = self.core.hooks.pop_front() {
            if let HookCall::PseudoMessage {
                module,
                from,
                session,
                to,
                text,
                notice,
            } = &call
            {
                let mut ctx = Ctx::new(&mut self.core, *module);
                self.modules[*module]
                    .on_pseudo_message(&mut ctx, *from, *session, *to, text, *notice);
                continue;
            }
            for (i, m) in self.modules.iter_mut().enumerate() {
                let mut ctx = Ctx::new(&mut self.core, i);
                match &call {
                    HookCall::Registered { user } => m.on_registered(&mut ctx, *user),
                    HookCall::Join {
                        user,
                        channel,
                        created,
                    } => m.on_join(&mut ctx, *user, channel, *created),
                    HookCall::Nick { user, old, new } => m.on_nick(&mut ctx, *user, old, new),
                    HookCall::SessionClosed {
                        session,
                        user,
                        reason,
                    } => m.on_session_closed(&mut ctx, *session, *user, reason),
                    HookCall::ChannelChanged { channel } => m.on_channel_changed(&mut ctx, channel),
                    HookCall::PseudoMessage { .. } => unreachable!("handled above"),
                }
            }
        }
    }
}
