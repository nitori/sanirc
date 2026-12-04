//! Native services for sanircd: one module ([`Services`]) with NickServ
//! (accounts, SASL, the IRCv3 REGISTER command, nick protection) and
//! ChanServ (registered channels, access lists).
//!
//! Accounts and registered channels live in memory, loaded from the store
//! before the server listens, so ranks are right from the first client on.
//! Changes that confirm something to a user (a registration, a new
//! password, an access change) are confirmed only once the store has
//! committed them; password hashing and those writes run as jobs, off the
//! core thread. See `docs/server/design.md`.

mod accounts;
mod certs;
mod channels;
mod chanserv;
mod guard;
mod nickserv;
mod register;
mod sasl;

use std::collections::HashMap;
use std::time::Duration;

use sanircd_core::proto::numeric::*;
use sanircd_core::{
    CapSpec, ChannelState, CommandSpec, Ctx, Job, JobId, JobResult, Module, PseudoUser, SessionId,
    UserId,
};
use sanircd_store::{AccountRecord, Snapshot, Store, StoreError};

use accounts::Accounts;
use channels::{Channels, RegChannel, Role};
use chanserv::CHANSERV;
use sanircd_core::password;
pub use sanircd_core::password::HashCost;

const NICKSERV: &str = "NickServ";

#[derive(Clone, Debug)]
pub struct ServicesConfig {
    /// How long someone may use a registered nick without logging in.
    pub guard_delay: Duration,
    /// Failed logins (IDENTIFY, SASL, DROP) per connection before it is
    /// closed.
    pub max_failed_logins: u32,
    pub min_password_len: usize,
    pub hash_cost: HashCost,
    /// The number of the first `Guest<n>` nick.
    pub first_guest: u32,
    /// Client certificate fingerprints per account (NickServ CERT ADD). 0
    /// turns client certificates off: no CERT, no SASL EXTERNAL (stored
    /// fingerprints are kept for when they are turned on again).
    pub max_certs: usize,
}

impl Default for ServicesConfig {
    fn default() -> Self {
        Self {
            guard_delay: Duration::from_secs(30),
            max_failed_logins: 5,
            min_password_len: 8,
            hash_cost: HashCost::Default,
            first_guest: 10_000,
            max_certs: 5,
        }
    }
}

/// Per connection: SASL progress and failed logins.
#[derive(Default)]
struct SessionState {
    sasl: sasl::Sasl,
    failures: u32,
    /// An IDENTIFY or SASL check is running.
    login_pending: bool,
}

/// How a registration was asked for, which decides how it is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Via {
    NickServ,
    /// The IRCv3 `REGISTER` command.
    Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoginVia {
    Identify,
    Sasl,
}

/// What a running job is for.
enum Pending {
    Register {
        session: SessionId,
        user: UserId,
        name: String,
        via: Via,
    },
    Login {
        session: SessionId,
        user: UserId,
        name: String,
        via: LoginVia,
    },
    SetPassword {
        user: UserId,
        name: String,
    },
    SetCloak {
        user: UserId,
        name: String,
        cloak: bool,
    },
    /// CERT ADD (`add`) or CERT DEL.
    Cert {
        user: UserId,
        name: String,
        fingerprint: String,
        add: bool,
    },
    Drop {
        session: SessionId,
        user: UserId,
        name: String,
    },
    ChanRegister {
        user: UserId,
        channel: Box<RegChannel>,
    },
    ChanAccess {
        user: UserId,
        channel: String,
        account: String,
        /// `None` removes the entry.
        role: Option<Role>,
        by: String,
        at: i64,
    },
    ChanFounder {
        user: UserId,
        channel: String,
        new: String,
        old: String,
    },
    ChanDrop {
        user: UserId,
        channel: String,
    },
}

/// What a job returns.
enum Outcome {
    Registered(Result<AccountRecord, StoreError>),
    Verified(bool),
    PasswordSet(Result<String, StoreError>),
    Dropped(DropResult),
    /// A confirmed store write (ChanServ).
    Stored(Result<(), StoreError>),
}

enum DropResult {
    WrongPassword,
    Done,
    Failed(StoreError),
}

pub struct Services {
    config: ServicesConfig,
    store: Store,
    accounts: Accounts,
    channels: Channels,
    sessions: HashMap<SessionId, SessionState>,
    /// Who is logged in to which account (its registered name).
    logged_in: HashMap<UserId, String>,
    jobs: HashMap<JobId, Pending>,
    /// Nick protection timers: token → (user, nick it was set for).
    guards: HashMap<u64, (UserId, String)>,
    next_token: u64,
    next_guest: u32,
}

impl Services {
    /// Services over `store`, with the accounts and channels from its
    /// `snapshot` (load it before the server starts listening).
    pub fn new(config: ServicesConfig, store: Store, snapshot: Snapshot) -> Self {
        Self {
            next_guest: config.first_guest,
            config,
            store,
            accounts: Accounts::load(snapshot.accounts),
            channels: Channels::load(snapshot.channels),
            sessions: HashMap::new(),
            logged_in: HashMap::new(),
            jobs: HashMap::new(),
            guards: HashMap::new(),
            next_token: 0,
        }
    }

    fn state(&mut self, session: SessionId) -> &mut SessionState {
        self.sessions.entry(session).or_default()
    }

    fn spawn(
        &mut self,
        ctx: &mut Ctx,
        pending: Pending,
        job: impl FnOnce() -> Outcome + Send + 'static,
    ) {
        let job: Job = Box::new(move || Box::new(job()) as JobResult);
        let id = ctx.spawn(job);
        self.jobs.insert(id, pending);
    }

    /// Hash `password` and create the account `name` (reserved already);
    /// the answer comes when it is on disk.
    fn start_register(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        user: UserId,
        name: &str,
        password: &str,
        via: Via,
    ) {
        let (store, cost, now) = (self.store.clone(), self.config.hash_cost, ctx.now().unix());
        let (record_name, password) = (name.to_string(), password.to_string());
        let pending = Pending::Register {
            session,
            user,
            name: name.to_string(),
            via,
        };
        self.spawn(ctx, pending, move || {
            let record = AccountRecord {
                name: record_name,
                password: password::hash(&password, cost),
                registered: now,
                last_seen: now,
                cloak: true,
                certs: Vec::new(),
            };
            Outcome::Registered(store.create_account(record.clone()).map(|()| record))
        });
    }

    /// Check `password` against account `name`, for IDENTIFY or SASL.
    fn start_login(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        user: UserId,
        name: &str,
        password: &str,
        via: LoginVia,
    ) {
        let Some(account) = self.accounts.get(name) else {
            return;
        };
        let (stored, password) = (account.password.clone(), password.to_string());
        let pending = Pending::Login {
            session,
            user,
            name: account.name.clone(),
            via,
        };
        self.state(session).login_pending = true;
        self.spawn(ctx, pending, move || {
            Outcome::Verified(password::verify(&password, &stored))
        });
    }

    /// Log `user` in to account `name`: account-notify, `900` to the
    /// session that asked. An account that doesn't want a cloak (SET CLOAK
    /// OFF) turns `+x` off; with SASL that's before registration, so the
    /// user is never shown cloaked.
    fn log_in(&mut self, ctx: &mut Ctx, session: SessionId, user: UserId, name: &str) {
        if ctx.user(user).is_none() {
            return;
        }
        if self.accounts.get(name).is_some_and(|a| !a.cloak) {
            ctx.set_cloaked(user, false);
        }
        ctx.set_account(user, Some(name));
        let Some(info) = ctx.user(user) else {
            return;
        };
        let mask = format!("{}!{}@{}", info.nick, info.user, info.host);
        let text = format!("You are now logged in as {name}");
        ctx.numeric(session, RPL_LOGGEDIN, [mask.as_str(), name, text.as_str()]);
        self.logged_in.insert(user, name.to_string());
        self.state(session).failures = 0;
        self.touch(ctx, name);
        // Ranks in registered channels the user is in already.
        self.give_ranks_everywhere(ctx, user);
    }

    /// Log `user` out: account-notify, `901` to each of its sessions.
    fn log_out(&mut self, ctx: &mut Ctx, user: UserId) {
        if let Some(name) = self.logged_in.remove(&user) {
            self.touch(ctx, &name);
        }
        let Some(info) = ctx.user(user) else {
            return;
        };
        ctx.set_account(user, None);
        let mask = format!("{}!{}@{}", info.nick, info.user, info.host);
        for session in info.sessions {
            ctx.numeric(
                session,
                RPL_LOGGEDOUT,
                [mask.as_str(), "You are now logged out"],
            );
        }
    }

    /// Record now as the account's last use (not waited for).
    fn touch(&mut self, ctx: &Ctx, name: &str) {
        let now = ctx.now().unix();
        if let Some(account) = self.accounts.get_mut(name) {
            account.last_seen = now;
        }
        self.store.touch(name, now);
    }

    /// Count a failed login; close the connection after too many.
    fn fail(&mut self, ctx: &mut Ctx, session: SessionId) {
        let max = self.config.max_failed_logins;
        let state = self.state(session);
        state.failures += 1;
        if state.failures >= max {
            ctx.disconnect(session, "Too many failed login attempts");
        }
    }

    /// The account the user is logged in to, if any.
    fn account_of(&self, user: UserId) -> Option<&str> {
        self.logged_in.get(&user).map(String::as_str)
    }
}

fn notice(ctx: &mut Ctx, user: UserId, text: &str) {
    ctx.notice(NICKSERV, user, text);
}

impl Module for Services {
    fn name(&self) -> &str {
        "services"
    }

    fn caps(&self) -> Vec<CapSpec> {
        vec![
            CapSpec::new("sasl").value(self.mechanisms()),
            CapSpec::new("draft/account-registration").value("before-connect"),
        ]
    }

    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new("AUTHENTICATE", 1)
                .before_registration()
                .requires_cap("sasl")
                .usage("AUTHENTICATE <mechanism> | <base64 data> | *"),
            CommandSpec::new("REGISTER", 3)
                .before_registration()
                .requires_cap("draft/account-registration")
                .usage("REGISTER <account|*> <email|*> <password>"),
        ]
    }

    fn pseudo_users(&self) -> Vec<PseudoUser> {
        vec![
            PseudoUser::new(NICKSERV, "Nickname services"),
            PseudoUser::new(CHANSERV, "Channel services"),
        ]
    }

    fn on_command(&mut self, ctx: &mut Ctx, session: SessionId, command: &str, params: &[String]) {
        match command {
            "AUTHENTICATE" => self.authenticate(ctx, session, &params[0]),
            "REGISTER" => self.register_command(ctx, session, params),
            _ => {}
        }
    }

    fn on_pseudo_message(
        &mut self,
        ctx: &mut Ctx,
        from: UserId,
        session: SessionId,
        to: UserId,
        text: &str,
        notice: bool,
    ) {
        // Notices are never answered.
        if notice {
            return;
        }
        let is_chanserv = ctx.user(to).is_some_and(|u| u.nick == CHANSERV);
        if is_chanserv {
            self.chanserv(ctx, from, text);
        } else {
            self.nickserv(ctx, from, session, text);
        }
    }

    fn channel_template(&mut self, _ctx: &mut Ctx, channel: &str) -> Option<ChannelState> {
        self.chan_template(channel)
    }

    fn on_join(&mut self, ctx: &mut Ctx, user: UserId, channel: &str, _created: bool) {
        self.give_ranks(ctx, user, channel);
    }

    fn on_channel_changed(&mut self, ctx: &mut Ctx, channel: &str) {
        self.chan_changed(ctx, channel);
    }

    fn on_registered(&mut self, ctx: &mut Ctx, user: UserId) {
        self.guard(ctx, user);
    }

    fn on_nick(&mut self, ctx: &mut Ctx, user: UserId, _old: &str, _new: &str) {
        self.guard(ctx, user);
    }

    fn on_cap_end(&mut self, ctx: &mut Ctx, session: SessionId) {
        self.sasl_cap_end(ctx, session);
    }

    fn on_session_closed(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        user: UserId,
        _reason: &str,
    ) {
        self.sessions.remove(&session);
        // The user is gone with its last session.
        if ctx.user(user).is_none()
            && let Some(name) = self.logged_in.remove(&user)
        {
            self.touch(ctx, &name);
        }
    }

    fn on_job_done(&mut self, ctx: &mut Ctx, job: JobId, result: JobResult) {
        let Some(pending) = self.jobs.remove(&job) else {
            return;
        };
        let Ok(outcome) = result.downcast::<Outcome>() else {
            return;
        };
        match (pending, *outcome) {
            (
                Pending::Register {
                    session,
                    user,
                    name,
                    via,
                },
                Outcome::Registered(result),
            ) => self.registered(ctx, session, user, &name, via, result),
            (
                Pending::Login {
                    session,
                    user,
                    name,
                    via,
                },
                Outcome::Verified(ok),
            ) => self.login_checked(ctx, session, user, &name, via, ok),
            (Pending::SetPassword { user, name }, Outcome::PasswordSet(result)) => {
                self.password_set(ctx, user, &name, result);
            }
            (
                Pending::Drop {
                    session,
                    user,
                    name,
                },
                Outcome::Dropped(result),
            ) => self.dropped(ctx, session, user, &name, result),
            (Pending::SetCloak { user, name, cloak }, Outcome::Stored(result)) => {
                self.cloak_set(ctx, user, &name, cloak, result);
            }
            (
                Pending::Cert {
                    user,
                    name,
                    fingerprint,
                    add,
                },
                Outcome::Stored(result),
            ) => self.cert_stored(ctx, user, &name, &fingerprint, add, result),
            (pending, Outcome::Stored(result)) => self.chan_stored(ctx, pending, result),
            _ => {}
        }
    }

    fn on_timer(&mut self, ctx: &mut Ctx, token: u64) {
        self.guard_due(ctx, token);
    }
}

impl Services {
    /// A registration finished (or failed); answered the way it was asked.
    fn registered(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        user: UserId,
        name: &str,
        via: Via,
        result: Result<AccountRecord, StoreError>,
    ) {
        let record = match result {
            Ok(record) => record,
            Err(e) => {
                self.accounts.release(name);
                ctx.log(format!("NickServ: registering {name} failed: {e}"));
                match via {
                    Via::NickServ => {
                        notice(ctx, user, "Registration failed. Please try again later.")
                    }
                    Via::Command => ctx.send(
                        session,
                        None,
                        "FAIL",
                        [
                            "REGISTER",
                            "TEMPORARILY_UNAVAILABLE",
                            name,
                            "Registration failed, please try again later",
                        ],
                    ),
                }
                return;
            }
        };
        let name = record.name.clone();
        self.accounts.activate(record);
        ctx.log(format!("NickServ: account {name} registered"));
        // The user may have left in the meantime: the account stays.
        if ctx.user(user).is_none() {
            return;
        }
        match via {
            Via::NickServ => {
                self.log_in(ctx, session, user, &name);
                notice(
                    ctx,
                    user,
                    &format!("Account {name} registered. You are now logged in."),
                );
            }
            Via::Command => {
                ctx.send(
                    session,
                    None,
                    "REGISTER",
                    ["SUCCESS", name.as_str(), "Account successfully registered"],
                );
                self.log_in(ctx, session, user, &name);
            }
        }
    }

    /// An IDENTIFY or SASL password check finished.
    fn login_checked(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        user: UserId,
        name: &str,
        via: LoginVia,
        ok: bool,
    ) {
        self.state(session).login_pending = false;
        if ctx.user(user).is_none() {
            return;
        }
        match via {
            LoginVia::Identify => {
                if ok {
                    self.log_in(ctx, session, user, name);
                    notice(ctx, user, &format!("You are now logged in as {name}."));
                } else {
                    notice(ctx, user, "Invalid account name or password.");
                    self.fail(ctx, session);
                }
            }
            LoginVia::Sasl => self.sasl_checked(ctx, session, user, name, ok),
        }
    }
}
