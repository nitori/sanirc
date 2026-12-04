//! `/msg NickServ <command>`: REGISTER, IDENTIFY, LOGOUT, INFO,
//! SET PASSWORD, DROP, GHOST, HELP (and CERT, in `certs`). Passwords are
//! single words here (SASL has no such limit).

use sanircd_core::{Ctx, SessionId, UserId, casefold, utc_date};
use sanircd_store::StoreError;

use crate::{DropResult, LoginVia, Outcome, Pending, Services, Via, notice, password};

const HELP: &[(&str, &str, &str)] = &[
    (
        "REGISTER",
        "REGISTER <password>",
        "Register your current nick as an account and log in.",
    ),
    (
        "IDENTIFY",
        "IDENTIFY [account] <password>",
        "Log in. Connections that use SASL log in with SASL instead.",
    ),
    ("LOGOUT", "LOGOUT", "Log out of your account."),
    (
        "INFO",
        "INFO [account]",
        "Show when an account was registered and last seen.",
    ),
    (
        "SET",
        "SET PASSWORD <new password> | SET CLOAK ON|OFF",
        "Change your password, or whether your host is cloaked (logged in).",
    ),
    (
        "CERT",
        "CERT ADD [fingerprint] | CERT DEL [fingerprint] | CERT LIST",
        "Manage the client certificates that log in to your account with SASL EXTERNAL \
         (logged in). Without a fingerprint: this connection's certificate.",
    ),
    (
        "DROP",
        "DROP <password>",
        "Delete your account (logged in).",
    ),
    (
        "GHOST",
        "GHOST <nick>",
        "Disconnect someone else using your account's nick (logged in).",
    ),
    (
        "HELP",
        "HELP [command]",
        "This help, or help on one command.",
    ),
];

impl Services {
    pub(crate) fn nickserv(&mut self, ctx: &mut Ctx, user: UserId, session: SessionId, text: &str) {
        let mut words = text.split_whitespace();
        let Some(command) = words.next() else {
            return;
        };
        let args: Vec<&str> = words.collect();
        match command.to_ascii_uppercase().as_str() {
            "HELP" => help(ctx, user, args.first().copied(), self.certs_enabled()),
            "REGISTER" => self.ns_register(ctx, session, user, &args),
            "IDENTIFY" | "LOGIN" => self.ns_identify(ctx, session, user, &args),
            "LOGOUT" => self.ns_logout(ctx, user),
            "INFO" => self.ns_info(ctx, user, &args),
            "SET" => self.ns_set(ctx, user, &args),
            "CERT" => self.ns_cert(ctx, session, user, &args),
            "DROP" => self.ns_drop(ctx, session, user, &args),
            "GHOST" => self.ns_ghost(ctx, user, &args),
            other => notice(
                ctx,
                user,
                &format!("Unknown command {other}. /msg NickServ HELP lists the commands."),
            ),
        }
    }

    fn ns_register(&mut self, ctx: &mut Ctx, session: SessionId, user: UserId, args: &[&str]) {
        let Some(&password) = args.first() else {
            return syntax(ctx, user, "REGISTER");
        };
        if let Some(account) = self.account_of(user) {
            let text = format!("You are already logged in as {account}.");
            return notice(ctx, user, &text);
        }
        let Some(info) = ctx.user(user) else {
            return;
        };
        let nick = info.nick;
        if self.accounts.taken(&nick) {
            return notice(ctx, user, &format!("{nick} is already registered."));
        }
        if password.chars().count() < self.config.min_password_len {
            let text = format!(
                "Your password must be at least {} characters long.",
                self.config.min_password_len
            );
            return notice(ctx, user, &text);
        }
        self.accounts.reserve(&nick);
        self.start_register(ctx, session, user, &nick, password, Via::NickServ);
    }

    fn ns_identify(&mut self, ctx: &mut Ctx, session: SessionId, user: UserId, args: &[&str]) {
        if ctx.session_has_cap(session, "sasl") {
            return notice(
                ctx,
                user,
                "This connection uses SASL: log in with SASL (your client's SASL settings) \
                 instead of IDENTIFY.",
            );
        }
        let Some(info) = ctx.user(user) else {
            return;
        };
        let (name, password) = match args {
            [password] => (info.nick.as_str(), *password),
            [name, password] => (*name, *password),
            _ => return syntax(ctx, user, "IDENTIFY"),
        };
        if let Some(account) = self.account_of(user) {
            let text = format!("You are already logged in as {account}.");
            return notice(ctx, user, &text);
        }
        if self.state(session).login_pending {
            return notice(ctx, user, "A login is already in progress.");
        }
        if self.accounts.get(name).is_none() {
            notice(ctx, user, "Invalid account name or password.");
            return self.fail(ctx, session);
        }
        self.start_login(ctx, session, user, name, password, LoginVia::Identify);
    }

    fn ns_logout(&mut self, ctx: &mut Ctx, user: UserId) {
        if self.account_of(user).is_none() {
            return notice(ctx, user, "You are not logged in.");
        }
        self.log_out(ctx, user);
        notice(ctx, user, "You are now logged out.");
    }

    fn ns_info(&mut self, ctx: &mut Ctx, user: UserId, args: &[&str]) {
        let name = match args.first() {
            Some(name) => name.to_string(),
            None => ctx.user(user).map(|i| i.nick).unwrap_or_default(),
        };
        let Some(account) = self.accounts.get(&name) else {
            return notice(ctx, user, &format!("{name} is not registered."));
        };
        let online = self
            .logged_in
            .values()
            .any(|a| casefold(a) == casefold(&account.name));
        let last_seen = if online {
            "online now".to_string()
        } else {
            utc_date(account.last_seen)
        };
        let mut lines = vec![
            format!("Account: {}", account.name),
            format!("Registered: {}", utc_date(account.registered)),
            format!("Last seen: {last_seen}"),
        ];
        // Settings: only for the account's own users.
        if self
            .account_of(user)
            .is_some_and(|a| casefold(a) == casefold(&account.name))
        {
            let cloak = if account.cloak { "on" } else { "off" };
            lines.push(format!("Cloak: {cloak}"));
            if self.certs_enabled() {
                lines.push(format!("Certificates: {}", account.certs.len()));
            }
        }
        for line in lines {
            notice(ctx, user, &line);
        }
    }

    fn ns_set(&mut self, ctx: &mut Ctx, user: UserId, args: &[&str]) {
        let [option, new] = args else {
            return syntax(ctx, user, "SET");
        };
        if option.eq_ignore_ascii_case("CLOAK") {
            return self.ns_set_cloak(ctx, user, new);
        }
        if !option.eq_ignore_ascii_case("PASSWORD") {
            return syntax(ctx, user, "SET");
        }
        let Some(name) = self.account_of(user).map(String::from) else {
            return notice(ctx, user, "You must be logged in to change your password.");
        };
        if new.chars().count() < self.config.min_password_len {
            let text = format!(
                "Your password must be at least {} characters long.",
                self.config.min_password_len
            );
            return notice(ctx, user, &text);
        }
        let (store, cost, new) = (self.store.clone(), self.config.hash_cost, new.to_string());
        let target = name.clone();
        self.spawn(ctx, Pending::SetPassword { user, name }, move || {
            let hash = password::hash(&new, cost);
            Outcome::PasswordSet(store.set_password(&target, &hash).map(|()| hash))
        });
    }

    /// `SET CLOAK ON|OFF`: saved first, then applied to everyone logged in
    /// to the account (user mode `+x`).
    fn ns_set_cloak(&mut self, ctx: &mut Ctx, user: UserId, value: &str) {
        let cloak = match value.to_ascii_uppercase().as_str() {
            "ON" => true,
            "OFF" => false,
            _ => return syntax(ctx, user, "SET"),
        };
        let Some(name) = self.account_of(user).map(String::from) else {
            return notice(ctx, user, "You must be logged in to change that.");
        };
        let store = self.store.clone();
        let target = name.clone();
        let pending = Pending::SetCloak { user, name, cloak };
        self.spawn(ctx, pending, move || {
            Outcome::Stored(store.set_cloak(&target, cloak))
        });
    }

    pub(crate) fn cloak_set(
        &mut self,
        ctx: &mut Ctx,
        user: UserId,
        name: &str,
        cloak: bool,
        result: Result<(), StoreError>,
    ) {
        if let Err(e) = result {
            ctx.log(format!("NickServ: SET CLOAK for {name} failed: {e}"));
            if ctx.user(user).is_some() {
                notice(ctx, user, "That didn't work. Please try again later.");
            }
            return;
        }
        if let Some(account) = self.accounts.get_mut(name) {
            account.cloak = cloak;
        }
        let mut users: Vec<UserId> = self
            .logged_in
            .iter()
            .filter(|(_, a)| casefold(a) == casefold(name))
            .map(|(u, _)| *u)
            .collect();
        users.sort_unstable();
        for u in users {
            ctx.set_cloaked(u, cloak);
        }
        if ctx.user(user).is_some() {
            let text = if cloak {
                "Your host is hidden behind a cloak when you log in."
            } else {
                "Your real host is shown when you log in."
            };
            notice(ctx, user, text);
        }
    }

    pub(crate) fn password_set(
        &mut self,
        ctx: &mut Ctx,
        user: UserId,
        name: &str,
        result: Result<String, StoreError>,
    ) {
        match result {
            Ok(hash) => {
                if let Some(account) = self.accounts.get_mut(name) {
                    account.password = hash;
                }
                ctx.log(format!("NickServ: password of {name} changed"));
                if ctx.user(user).is_some() {
                    notice(ctx, user, "Your password has been changed.");
                }
            }
            Err(e) => {
                ctx.log(format!(
                    "NickServ: changing the password of {name} failed: {e}"
                ));
                if ctx.user(user).is_some() {
                    notice(
                        ctx,
                        user,
                        "Changing your password failed. Please try again later.",
                    );
                }
            }
        }
    }

    fn ns_drop(&mut self, ctx: &mut Ctx, session: SessionId, user: UserId, args: &[&str]) {
        let [given] = args else {
            return syntax(ctx, user, "DROP");
        };
        let Some(name) = self.account_of(user).map(String::from) else {
            return notice(ctx, user, "You must be logged in to drop your account.");
        };
        let Some(account) = self.accounts.get(&name) else {
            return;
        };
        let (store, stored, given) = (
            self.store.clone(),
            account.password.clone(),
            given.to_string(),
        );
        let target = name.clone();
        let pending = Pending::Drop {
            session,
            user,
            name,
        };
        self.spawn(ctx, pending, move || {
            Outcome::Dropped(if !password::verify(&given, &stored) {
                DropResult::WrongPassword
            } else {
                match store.drop_account(&target) {
                    Ok(()) => DropResult::Done,
                    Err(e) => DropResult::Failed(e),
                }
            })
        });
    }

    pub(crate) fn dropped(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        user: UserId,
        name: &str,
        result: DropResult,
    ) {
        match result {
            DropResult::WrongPassword => {
                if ctx.user(user).is_some() {
                    notice(ctx, user, "Wrong password.");
                    self.fail(ctx, session);
                }
            }
            DropResult::Failed(e) => {
                ctx.log(format!("NickServ: dropping {name} failed: {e}"));
                if ctx.user(user).is_some() {
                    notice(
                        ctx,
                        user,
                        "Dropping the account failed. Please try again later.",
                    );
                }
            }
            DropResult::Done => {
                self.accounts.remove(name);
                ctx.log(format!("NickServ: account {name} dropped"));
                // Its channels went with it (the store cascades the same way).
                for channel in self.channels.account_dropped(name) {
                    ctx.set_registered(&channel, false);
                    ctx.log(format!(
                        "ChanServ: {channel} dropped with its founder's account"
                    ));
                }
                let users: Vec<UserId> = self
                    .logged_in
                    .iter()
                    .filter(|(_, a)| casefold(a) == casefold(name))
                    .map(|(u, _)| *u)
                    .collect();
                for u in users {
                    self.log_out(ctx, u);
                }
                if ctx.user(user).is_some() {
                    notice(ctx, user, &format!("Account {name} has been dropped."));
                }
            }
        }
    }

    fn ns_ghost(&mut self, ctx: &mut Ctx, user: UserId, args: &[&str]) {
        let [nick] = args else {
            return syntax(ctx, user, "GHOST");
        };
        let Some(account) = self.account_of(user).map(String::from) else {
            return notice(ctx, user, "You must be logged in to ghost a nick.");
        };
        let Some(target) = ctx.find_nick(nick) else {
            return notice(ctx, user, &format!("{nick} is not online."));
        };
        if target == user {
            return notice(ctx, user, "That is you.");
        }
        let Some(info) = ctx.user(target) else {
            return;
        };
        if info.pseudo || casefold(nick) != casefold(&account) {
            return notice(ctx, user, &format!("{nick} is not your account's nick."));
        }
        for session in info.sessions {
            ctx.disconnect(session, "Ghosted!");
        }
        notice(ctx, user, &format!("{} has been ghosted.", info.nick));
    }
}

/// `certs`: client certificates are on (otherwise CERT isn't listed).
fn help(ctx: &mut Ctx, user: UserId, topic: Option<&str>, certs: bool) {
    let entries = HELP.iter().filter(|(c, ..)| certs || *c != "CERT");
    match topic {
        Some(topic) => match entries
            .clone()
            .find(|(c, ..)| c.eq_ignore_ascii_case(topic))
        {
            Some((_, usage, text)) => {
                notice(ctx, user, &format!("Syntax: {usage}"));
                notice(ctx, user, text);
            }
            None => notice(ctx, user, &format!("No help for {topic}.")),
        },
        None => {
            notice(ctx, user, "NickServ manages accounts. Commands:");
            for (_, usage, text) in entries {
                notice(ctx, user, &format!("{usage}: {text}"));
            }
        }
    }
}

pub(crate) fn syntax(ctx: &mut Ctx, user: UserId, command: &str) {
    if let Some((_, usage, _)) = HELP.iter().find(|(c, ..)| *c == command) {
        notice(ctx, user, &format!("Syntax: {usage}"));
    }
}
