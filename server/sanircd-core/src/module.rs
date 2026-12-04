//! The module API: how code outside the core (services first) adds
//! commands, capabilities, ISUPPORT tokens and pseudo-users, hooks into what
//! happens, and runs slow work.
//!
//! A module only acts through [`Ctx`], a facade over the core state that
//! keeps the core's invariants (nick table, membership, delivery). Hooks
//! that report something that happened (`on_join`, `on_nick`, …) run after
//! the input that caused them, so a module is never re-entered while it
//! runs. Only `can_join` and `on_command`/`on_cap_end` are called directly.

use std::any::Any;
use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use crate::caps::{ACCOUNT_NOTIFY, CapSpec};
use crate::core::{Core, key};
use crate::rank;
use crate::server::{JobId, SessionId, Time, UserId};

/// Slow work run outside the core: hashing a password, a durable write.
/// The driver runs it and hands the result back with
/// [`Server::job_done`](crate::Server::job_done).
pub type Job = Box<dyn FnOnce() -> JobResult + Send>;

/// What a job returns; the module that started it downcasts it.
pub type JobResult = Box<dyn Any + Send>;

/// A command a module handles.
#[derive(Clone, Debug)]
pub struct CommandSpec {
    pub name: String,
    pub min_params: usize,
    pub before_registration: bool,
    /// Only accepted from sessions that enabled this capability; others get
    /// `421` as if it didn't exist.
    pub requires_cap: Option<String>,
    /// The syntax, e.g. `REGISTER <account> <email> <password>`: shown by
    /// HELP and with `461` when parameters are missing.
    pub usage: Option<String>,
}

impl CommandSpec {
    pub fn new(name: impl Into<String>, min_params: usize) -> Self {
        Self {
            name: name.into().to_ascii_uppercase(),
            min_params,
            before_registration: false,
            requires_cap: None,
            usage: None,
        }
    }

    pub fn usage(mut self, usage: impl Into<String>) -> Self {
        self.usage = Some(usage.into());
        self
    }

    pub fn before_registration(mut self) -> Self {
        self.before_registration = true;
        self
    }

    pub fn requires_cap(mut self, cap: impl Into<String>) -> Self {
        self.requires_cap = Some(cap.into());
        self
    }
}

/// A user the module speaks as (NickServ, ChanServ). It has no connection,
/// shows up in WHOIS and its nick is reserved.
#[derive(Clone, Debug)]
pub struct PseudoUser {
    pub nick: String,
    pub user: String,
    pub realname: String,
}

impl PseudoUser {
    pub fn new(nick: impl Into<String>, realname: impl Into<String>) -> Self {
        let nick = nick.into();
        Self {
            user: nick.clone(),
            nick,
            realname: realname.into(),
        }
    }
}

/// Why a join was refused: a numeric with its text, e.g. `477`.
#[derive(Clone, Debug)]
pub struct Refusal {
    pub numeric: u16,
    pub text: String,
}

/// A notification for modules, queued while an input is handled.
#[derive(Debug)]
pub enum HookCall {
    Registered {
        user: UserId,
    },
    Join {
        user: UserId,
        channel: String,
        created: bool,
    },
    Nick {
        user: UserId,
        old: String,
        new: String,
    },
    SessionClosed {
        session: SessionId,
        user: UserId,
        reason: String,
    },
    PseudoMessage {
        module: usize,
        from: UserId,
        session: SessionId,
        to: UserId,
        text: String,
        notice: bool,
    },
    /// A registered channel's topic, flags, key, limit or bans changed.
    ChannelChanged {
        channel: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicInfo {
    pub text: String,
    pub setter: String,
    pub set_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BanInfo {
    pub mask: String,
    pub setter: String,
    pub set_at: i64,
}

/// A channel's state worth keeping: what a registered channel remembers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelState {
    pub topic: Option<TopicInfo>,
    /// Flag modes, e.g. `nt`.
    pub flags: String,
    pub key: Option<String>,
    pub limit: Option<usize>,
    pub bans: Vec<BanInfo>,
    /// Ban exceptions (`+e`).
    pub excepts: Vec<BanInfo>,
    /// Invite exceptions (`+I`).
    pub invex: Vec<BanInfo>,
}

/// What a module may see of a channel.
#[derive(Clone, Debug)]
pub struct ChannelInfo {
    pub name: String,
    pub registered: bool,
    pub state: ChannelState,
    /// Members with the mode letters of their ranks, highest first (`qo`).
    pub members: Vec<(UserId, String)>,
}

/// A server module. Every hook has a default that does nothing.
pub trait Module: Send {
    fn name(&self) -> &str;

    fn caps(&self) -> Vec<CapSpec> {
        Vec::new()
    }

    fn commands(&self) -> Vec<CommandSpec> {
        Vec::new()
    }

    fn isupport(&self) -> Vec<String> {
        Vec::new()
    }

    fn pseudo_users(&self) -> Vec<PseudoUser> {
        Vec::new()
    }

    /// One of the module's commands. `params` passed the minimum count.
    fn on_command(&mut self, ctx: &mut Ctx, session: SessionId, command: &str, params: &[String]) {
        let _ = (ctx, session, command, params);
    }

    /// Before `user` joins `channel` (which may not exist yet). The first
    /// refusal of any module wins.
    fn can_join(&mut self, ctx: &mut Ctx, user: UserId, channel: &str) -> Result<(), Refusal> {
        let _ = (ctx, user, channel);
        Ok(())
    }

    /// After a join; `created` when the join created the channel.
    fn on_join(&mut self, ctx: &mut Ctx, user: UserId, channel: &str, created: bool) {
        let _ = (ctx, user, channel, created);
    }

    fn on_nick(&mut self, ctx: &mut Ctx, user: UserId, old: &str, new: &str) {
        let _ = (ctx, user, old, new);
    }

    /// The user completed registration (after the welcome burst).
    fn on_registered(&mut self, ctx: &mut Ctx, user: UserId) {
        let _ = (ctx, user);
    }

    /// A session ended. The user may be gone already (with its last session).
    fn on_session_closed(&mut self, ctx: &mut Ctx, session: SessionId, user: UserId, reason: &str) {
        let _ = (ctx, session, user, reason);
    }

    /// `CAP END` arrived; registration continues right after this returns.
    fn on_cap_end(&mut self, ctx: &mut Ctx, session: SessionId) {
        let _ = (ctx, session);
    }

    /// A PRIVMSG or NOTICE to one of the module's pseudo-users.
    fn on_pseudo_message(
        &mut self,
        ctx: &mut Ctx,
        from: UserId,
        session: SessionId,
        to: UserId,
        text: &str,
        notice: bool,
    ) {
        let _ = (ctx, from, session, to, text, notice);
    }

    /// A job this module spawned finished.
    fn on_job_done(&mut self, ctx: &mut Ctx, job: JobId, result: JobResult) {
        let _ = (ctx, job, result);
    }

    /// A timer set with [`Ctx::schedule`] is due.
    fn on_timer(&mut self, ctx: &mut Ctx, token: u64) {
        let _ = (ctx, token);
    }

    /// A JOIN is about to create `channel`. A module that keeps it
    /// (ChanServ) returns its saved state: the channel starts with it, is
    /// marked registered, and its creator gets no rank (the module gives
    /// ranks in `on_join`). The first module to answer wins.
    fn channel_template(&mut self, ctx: &mut Ctx, channel: &str) -> Option<ChannelState> {
        let _ = (ctx, channel);
        None
    }

    /// A registered channel's topic, flags, key, limit or bans changed.
    fn on_channel_changed(&mut self, ctx: &mut Ctx, channel: &str) {
        let _ = (ctx, channel);
    }
}

/// What a module may see of a user.
#[derive(Clone, Debug)]
pub struct UserInfo {
    pub nick: String,
    pub user: String,
    pub host: String,
    pub realname: String,
    pub account: Option<String>,
    pub registered: bool,
    pub away: Option<String>,
    pub sessions: Vec<SessionId>,
    /// A pseudo-user (of any module).
    pub pseudo: bool,
}

/// A module's handle on the core during a hook or command.
pub struct Ctx<'a> {
    core: &'a mut Core,
    module: usize,
}

impl fmt::Debug for Ctx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ctx").field("module", &self.module).finish()
    }
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(core: &'a mut Core, module: usize) -> Self {
        Self { core, module }
    }

    pub fn now(&self) -> Time {
        self.core.now
    }

    pub fn server_name(&self) -> &str {
        &self.core.config.name
    }

    pub fn user(&self, id: UserId) -> Option<UserInfo> {
        let u = self.core.users.get(&id)?;
        Some(UserInfo {
            nick: u.nick().to_string(),
            user: u.user().to_string(),
            host: u.host.clone(),
            realname: u.realname.clone(),
            account: u.account.clone(),
            registered: u.registered,
            away: u.away.clone(),
            sessions: u.sessions.clone(),
            pseudo: u.pseudo.is_some(),
        })
    }

    pub fn find_nick(&self, nick: &str) -> Option<UserId> {
        self.core.find_nick(nick)
    }

    /// The user behind a session.
    pub fn session_user(&self, session: SessionId) -> Option<UserId> {
        self.core.sessions.get(&session).map(|s| s.user)
    }

    /// The address a session connects from.
    pub fn session_ip(&self, session: SessionId) -> Option<IpAddr> {
        self.core.sessions.get(&session).map(|s| s.ip)
    }

    /// Whether a session is connected over TLS.
    pub fn session_tls(&self, session: SessionId) -> bool {
        self.core.sessions.get(&session).is_some_and(|s| s.tls)
    }

    /// The fingerprint of a session's TLS client certificate (SHA-256,
    /// lowercase hex), if it presented one.
    pub fn session_certfp(&self, session: SessionId) -> Option<String> {
        self.core.sessions.get(&session)?.certfp.clone()
    }

    pub fn session_has_cap(&self, session: SessionId, cap: &str) -> bool {
        let Some(id) = self.core.caps.find(cap) else {
            return false;
        };
        self.core
            .sessions
            .get(&session)
            .is_some_and(|s| s.caps.has(id))
    }

    /// A numeric reply to one session.
    pub fn numeric<I>(&mut self, session: SessionId, numeric: u16, params: I)
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        if self.core.sessions.contains_key(&session) {
            self.core.numeric(session, numeric, params);
        }
    }

    /// A line with a verb to one session, from the server (or `source`).
    pub fn send<I>(&mut self, session: SessionId, source: Option<&str>, verb: &str, params: I)
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        if self.core.sessions.contains_key(&session) {
            self.core.reply(session, source, verb, params);
        }
    }

    /// A NOTICE from one of this module's pseudo-users to every session of
    /// a user.
    pub fn notice(&mut self, from: &str, to: UserId, text: &str) {
        self.message_as(from, to, "NOTICE", text);
    }

    /// A PRIVMSG from one of this module's pseudo-users.
    pub fn privmsg(&mut self, from: &str, to: UserId, text: &str) {
        self.message_as(from, to, "PRIVMSG", text);
    }

    fn message_as(&mut self, from: &str, to: UserId, verb: &str, text: &str) {
        let Some(source) = self.pseudo_prefix(from) else {
            return;
        };
        let Some(target) = self.core.users.get(&to) else {
            return;
        };
        let nick = target.nick().to_string();
        let event = self.core.user_event(&source, verb, [nick.as_str(), text]);
        let to = self.core.sessions_of([to]);
        self.core.deliver(&event, to);
    }

    /// The prefix of one of this module's pseudo-users.
    fn pseudo_prefix(&self, nick: &str) -> Option<String> {
        let id = self.core.find_nick(nick)?;
        let u = self.core.users.get(&id)?;
        (u.pseudo == Some(self.module)).then(|| u.prefix())
    }

    /// Log in (`Some`) or out (`None`).
    /// Everyone sharing a channel with the user and having `account-notify`
    /// gets `ACCOUNT <name>` (or `ACCOUNT *`). The numerics (`900`, `901`)
    /// are the module's to send.
    pub fn set_account(&mut self, user: UserId, account: Option<&str>) {
        let Some(u) = self.core.users.get_mut(&user) else {
            return;
        };
        if u.account.as_deref() == account {
            return;
        }
        u.account = account.map(String::from);
        let (registered, prefix) = (u.registered, u.prefix());
        match account {
            Some(name) => self.core.log(format!("{prefix} logged in as {name}")),
            None => self.core.log(format!("{prefix} logged out")),
        }
        if !registered {
            return;
        }
        let to = self.core.with_cap(
            self.core.sessions_of(self.core.neighbours(user)),
            ACCOUNT_NOTIFY,
        );
        if !to.is_empty() {
            let event = self
                .core
                .event_from(user, "ACCOUNT", [account.unwrap_or("*")]);
            self.core.deliver(&event, to);
        }
    }

    /// Turn the user's cloak (user mode `+x`) on or off, e.g. from an
    /// account's setting. After registration the user's sessions get the
    /// MODE line and the host changes; before, it just applies. Nothing
    /// without cloaking.
    pub fn set_cloaked(&mut self, user: UserId, on: bool) {
        self.core.set_cloaked(user, on);
    }

    /// Change a user's user name (as shown, e.g. with `~`) and host, e.g.
    /// for a vhost. Clients see `CHGHOST`, or a quit and rejoin without
    /// `chghost`. `false` if either value can't be part of a hostmask.
    /// The host is set as given: the next cloak change (`+x`/`-x`) replaces
    /// it, as vhosts aren't part of the shown-host rules yet.
    pub fn set_userhost(&mut self, user: UserId, username: &str, host: &str) -> bool {
        self.core.change_userhost(user, username, host)
    }

    /// Run [`Module::on_timer`] with `token` after `after`.
    pub fn schedule(&mut self, after: Duration, token: u64) {
        let at = self.core.now.instant + after;
        self.core.schedule(at, self.module, token);
    }

    /// Whether `nick` is a valid nick on this server (also for account names).
    pub fn valid_nick(&self, nick: &str) -> bool {
        crate::names::valid_nick(nick, self.core.config.limits.nick_len)
    }

    /// Grant (`on`) or take a rank (by its mode letter, `o`/`h`/`v`) in a
    /// channel, announced as a MODE from `source` (a pseudo-user of this
    /// module, or the server). Whether anything changed.
    pub fn set_rank(
        &mut self,
        source: Option<&str>,
        channel: &str,
        user: UserId,
        mode: u8,
        on: bool,
    ) -> bool {
        let Some(def) = rank::by_mode(mode) else {
            return false;
        };
        let k = key(channel);
        let Some(ch) = self.core.channels.get_mut(&k) else {
            return false;
        };
        let Some(ranks) = ch.members.get_mut(&user) else {
            return false;
        };
        if !ranks.set(def.rank, on) {
            return false;
        }
        let name = ch.name.clone();
        let source = match source.and_then(|s| self.pseudo_prefix(s)) {
            Some(prefix) => prefix,
            None => self.core.config.name.clone(),
        };
        let nick = self.core.user(user).nick().to_string();
        let letters = format!("{}{}", if on { '+' } else { '-' }, mode as char);
        let event = self
            .core
            .user_event(&source, "MODE", [name.as_str(), &letters, &nick]);
        let to = self.core.channel_sessions(&k, None);
        self.core.deliver(&event, to);
        true
    }

    /// A channel, if it exists right now.
    pub fn channel(&self, name: &str) -> Option<ChannelInfo> {
        let ch = self.core.channels.get(&key(name))?;
        Some(ChannelInfo {
            name: ch.name.clone(),
            registered: ch.registered,
            state: ch.state(),
            members: ch.members.iter().map(|(u, r)| (*u, r.modes())).collect(),
        })
    }

    /// The channels a user is in (their names).
    pub fn user_channels(&self, user: UserId) -> Vec<String> {
        let Some(u) = self.core.users.get(&user) else {
            return Vec::new();
        };
        u.channels
            .iter()
            .filter_map(|k| self.core.channels.get(k).map(|ch| ch.name.clone()))
            .collect()
    }

    /// Mark an existing channel registered or not (ChanServ REGISTER and
    /// DROP). False if there is no such channel.
    pub fn set_registered(&mut self, channel: &str, registered: bool) -> bool {
        match self.core.channels.get_mut(&key(channel)) {
            Some(ch) => {
                ch.registered = registered;
                true
            }
            None => false,
        }
    }

    /// Give a user another nick (nick protection, guest nicks). Fails when
    /// it is invalid or taken.
    pub fn force_nick(&mut self, user: UserId, nick: &str) -> bool {
        self.core.users.contains_key(&user)
            && crate::commands::change_nick(self.core, user, nick).is_ok()
    }

    /// Close a session with `ERROR`, and `reason` as the QUIT others see.
    pub fn disconnect(&mut self, session: SessionId, reason: &str) {
        self.core.remove_session(session, reason, Some(reason));
    }

    /// Run `job` outside the core; the result comes to
    /// [`Module::on_job_done`] with the returned ID.
    pub fn spawn(&mut self, job: Job) -> JobId {
        self.core.spawn_job(self.module, job)
    }

    pub fn log(&mut self, text: String) {
        self.core.log(text);
    }
}
