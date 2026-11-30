//! `/msg ChanServ <command>`: REGISTER, INFO, ACCESS, SET FOUNDER, DROP,
//! HELP; ranks from the access list on join and on login; the saved state
//! of registered channels (topic, modes, bans).

use std::collections::BTreeMap;

use sanircd_core::{ChannelState, Ctx, UserId, casefold, utc_date};
use sanircd_store::StoreError;

use crate::channels::{Access, RegChannel, Role, record_of, state_to_store};
use crate::{Outcome, Pending, Services};

pub const CHANSERV: &str = "ChanServ";

const HELP: &[(&str, &str, &str)] = &[
    (
        "REGISTER",
        "REGISTER <#channel>",
        "Register a channel you are an operator in; you become its founder (~).",
    ),
    (
        "INFO",
        "INFO <#channel>",
        "Show a channel's founder and registration date.",
    ),
    (
        "ACCESS",
        "ACCESS <#channel> LIST | ADD <account> <admin|op|halfop|voice> | DEL <account>",
        "The access list: who gets which rank on join. Admins and the founder change it.",
    ),
    (
        "SET",
        "SET <#channel> FOUNDER <account>",
        "Hand the channel to another account (founder only).",
    ),
    (
        "DROP",
        "DROP <#channel>",
        "Unregister a channel (founder only).",
    ),
    (
        "HELP",
        "HELP [command]",
        "This help, or help on one command.",
    ),
];

fn notice(ctx: &mut Ctx, user: UserId, text: &str) {
    ctx.notice(CHANSERV, user, text);
}

impl Services {
    pub(crate) fn chanserv(&mut self, ctx: &mut Ctx, user: UserId, text: &str) {
        let mut words = text.split_whitespace();
        let Some(command) = words.next() else {
            return;
        };
        let args: Vec<&str> = words.collect();
        match command.to_ascii_uppercase().as_str() {
            "HELP" => help(ctx, user, args.first().copied()),
            "REGISTER" => self.cs_register(ctx, user, &args),
            "INFO" => self.cs_info(ctx, user, &args),
            "ACCESS" => self.cs_access(ctx, user, &args),
            "SET" => self.cs_set(ctx, user, &args),
            "DROP" => self.cs_drop(ctx, user, &args),
            other => notice(
                ctx,
                user,
                &format!("Unknown command {other}. /msg ChanServ HELP lists the commands."),
            ),
        }
    }

    fn cs_register(&mut self, ctx: &mut Ctx, user: UserId, args: &[&str]) {
        let [name] = args else {
            return syntax(ctx, user, "REGISTER");
        };
        let Some(account) = self.account_of(user).map(String::from) else {
            return notice(ctx, user, "You must be logged in to register a channel.");
        };
        let Some(info) = ctx.channel(name) else {
            return notice(ctx, user, &format!("{name} doesn't exist. Join it first."));
        };
        if self.channels.taken(&info.name) {
            return notice(ctx, user, &format!("{} is already registered.", info.name));
        }
        let is_op = info
            .members
            .iter()
            .any(|(u, ranks)| *u == user && ranks.contains(['q', 'a', 'o']));
        if !is_op {
            let text = format!("You must be an operator in {} to register it.", info.name);
            return notice(ctx, user, &text);
        }
        let now = ctx.now().unix();
        let mut access = BTreeMap::new();
        access.insert(
            casefold(&account),
            Access {
                account: account.clone(),
                role: Role::Owner,
                added_by: account.clone(),
                added_at: now,
            },
        );
        let channel = RegChannel {
            name: info.name.clone(),
            founder: account,
            registered: now,
            state: info.state,
            access,
        };
        self.channels.reserve(&channel.name);
        let (store, record) = (self.store.clone(), record_of(&channel));
        let pending = Pending::ChanRegister {
            user,
            channel: Box::new(channel),
        };
        self.spawn(ctx, pending, move || {
            Outcome::Stored(store.create_channel(record))
        });
    }

    fn cs_info(&mut self, ctx: &mut Ctx, user: UserId, args: &[&str]) {
        let [name] = args else {
            return syntax(ctx, user, "INFO");
        };
        let Some(channel) = self.channels.get(name) else {
            return notice(ctx, user, &format!("{name} is not registered."));
        };
        let lines = [
            format!("Channel: {}", channel.name),
            format!("Founder: {}", channel.founder),
            format!("Registered: {}", utc_date(channel.registered)),
        ];
        for line in lines {
            notice(ctx, user, &line);
        }
    }

    fn cs_access(&mut self, ctx: &mut Ctx, user: UserId, args: &[&str]) {
        let (name, sub, rest) = match args {
            [name, sub, rest @ ..] => (*name, sub.to_ascii_uppercase(), rest),
            _ => return syntax(ctx, user, "ACCESS"),
        };
        let Some(account) = self.account_of(user).map(String::from) else {
            return notice(ctx, user, "You must be logged in to use the access list.");
        };
        let Some(channel) = self.channels.get(name) else {
            return notice(ctx, user, &format!("{name} is not registered."));
        };
        let (cname, own) = (channel.name.clone(), channel.role(&account));
        match (sub.as_str(), rest) {
            ("LIST", []) => {
                if own.is_none() {
                    let text = format!("You have no access to {cname}.");
                    return notice(ctx, user, &text);
                }
                let mut entries: Vec<(Role, String)> = channel
                    .access
                    .values()
                    .map(|a| (a.role, a.account.clone()))
                    .collect();
                if !channel.access.contains_key(&casefold(&channel.founder)) {
                    entries.push((Role::Owner, channel.founder.clone()));
                }
                entries.sort_by(|a, b| {
                    b.0.cmp(&a.0)
                        .then_with(|| casefold(&a.1).cmp(&casefold(&b.1)))
                });
                notice(ctx, user, &format!("Access list of {cname}:"));
                for (role, account) in entries {
                    notice(ctx, user, &format!("  {account}: {}", role.name()));
                }
                notice(ctx, user, "End of the list.");
            }
            ("ADD", [target, role]) => {
                let Some(role) = Role::parse(role) else {
                    return syntax(ctx, user, "ACCESS");
                };
                if role == Role::Owner {
                    let text =
                        format!("A channel has one owner, its founder: see SET {cname} FOUNDER.");
                    return notice(ctx, user, &text);
                }
                let Some(target_account) = self.accounts.get(target).map(|a| a.name.clone()) else {
                    return notice(ctx, user, &format!("{target} is not a registered account."));
                };
                let current = channel.role(&target_account);
                // Only above the role given, and above what they have now.
                let allowed = own.is_some_and(|own| {
                    own >= Role::Admin && role < own && current.is_none_or(|c| c < own)
                });
                if !allowed {
                    let text = format!("You can't give {target_account} that role in {cname}.");
                    return notice(ctx, user, &text);
                }
                self.store_access(ctx, user, &cname, &target_account, Some(role), &account);
            }
            ("DEL", [target]) => {
                let Some(target_account) = channel
                    .access
                    .get(&casefold(target))
                    .map(|a| a.account.clone())
                else {
                    return notice(ctx, user, &format!("{target} is not on the access list."));
                };
                let current = channel.role(&target_account);
                let is_self = casefold(&target_account) == casefold(&account);
                let allowed = current != Some(Role::Owner)
                    && (is_self
                        || own.is_some_and(|own| {
                            own >= Role::Admin && current.is_none_or(|c| c < own)
                        }));
                if !allowed {
                    let text = format!("You can't remove {target_account} from {cname}.");
                    return notice(ctx, user, &text);
                }
                self.store_access(ctx, user, &cname, &target_account, None, &account);
            }
            _ => syntax(ctx, user, "ACCESS"),
        }
    }

    fn store_access(
        &mut self,
        ctx: &mut Ctx,
        user: UserId,
        channel: &str,
        account: &str,
        role: Option<Role>,
        by: &str,
    ) {
        let now = ctx.now().unix();
        let store = self.store.clone();
        let (c, a, r, b) = (
            channel.to_string(),
            account.to_string(),
            role.map(Role::name),
            by.to_string(),
        );
        let pending = Pending::ChanAccess {
            user,
            channel: channel.to_string(),
            account: account.to_string(),
            role,
            by: by.to_string(),
            at: now,
        };
        self.spawn(ctx, pending, move || {
            Outcome::Stored(store.set_access(&c, &a, r, &b, now))
        });
    }

    fn cs_set(&mut self, ctx: &mut Ctx, user: UserId, args: &[&str]) {
        let [name, option, target] = args else {
            return syntax(ctx, user, "SET");
        };
        if !option.eq_ignore_ascii_case("FOUNDER") {
            return syntax(ctx, user, "SET");
        }
        let Some((channel, account)) = self.founder_check(ctx, user, name) else {
            return;
        };
        let Some(new) = self.accounts.get(target).map(|a| a.name.clone()) else {
            return notice(ctx, user, &format!("{target} is not a registered account."));
        };
        if casefold(&new) == casefold(&account) {
            return notice(
                ctx,
                user,
                &format!("You are the founder of {channel} already."),
            );
        }
        let store = self.store.clone();
        let (c, n, old, now) = (
            channel.clone(),
            new.clone(),
            account.clone(),
            ctx.now().unix(),
        );
        let pending = Pending::ChanFounder {
            user,
            channel,
            new,
            old: account,
        };
        // The old founder stays on the list, as admin.
        self.spawn(ctx, pending, move || {
            let result = store
                .set_founder(&c, &n)
                .and_then(|()| store.set_access(&c, &n, Some("owner"), &old, now))
                .and_then(|()| store.set_access(&c, &old, Some("admin"), &old, now));
            Outcome::Stored(result)
        });
    }

    fn cs_drop(&mut self, ctx: &mut Ctx, user: UserId, args: &[&str]) {
        let [name] = args else {
            return syntax(ctx, user, "DROP");
        };
        let Some((channel, _)) = self.founder_check(ctx, user, name) else {
            return;
        };
        let store = self.store.clone();
        let c = channel.clone();
        self.spawn(ctx, Pending::ChanDrop { user, channel }, move || {
            Outcome::Stored(store.drop_channel(&c))
        });
    }

    /// The channel's name and the user's account, if the user is its
    /// founder; otherwise tells them why not.
    fn founder_check(&self, ctx: &mut Ctx, user: UserId, name: &str) -> Option<(String, String)> {
        let Some(account) = self.account_of(user).map(String::from) else {
            notice(ctx, user, "You must be logged in.");
            return None;
        };
        let Some(channel) = self.channels.get(name) else {
            notice(ctx, user, &format!("{name} is not registered."));
            return None;
        };
        if casefold(&channel.founder) != casefold(&account) {
            notice(
                ctx,
                user,
                &format!("Only the founder of {} can do that.", channel.name),
            );
            return None;
        }
        Some((channel.name.clone(), account))
    }

    // ---- results of the store jobs ----

    pub(crate) fn chan_stored(
        &mut self,
        ctx: &mut Ctx,
        pending: Pending,
        result: Result<(), StoreError>,
    ) {
        match pending {
            Pending::ChanRegister { user, channel } => {
                let name = channel.name.clone();
                if let Err(e) = result {
                    self.channels.release(&name);
                    ctx.log(format!("ChanServ: registering {name} failed: {e}"));
                    return notice(ctx, user, "Registration failed. Please try again later.");
                }
                let founder = channel.founder.clone();
                self.channels.activate(*channel);
                ctx.set_registered(&name, true);
                ctx.log(format!("ChanServ: {name} registered by {founder}"));
                // The founder's ~ (if still there and still logged in).
                self.give_ranks(ctx, user, &name);
                notice(
                    ctx,
                    user,
                    &format!("{name} is now registered to {founder}."),
                );
            }
            Pending::ChanAccess {
                user,
                channel,
                account,
                role,
                by,
                at,
            } => {
                if let Err(e) = result {
                    ctx.log(format!("ChanServ: access change on {channel} failed: {e}"));
                    return notice(
                        ctx,
                        user,
                        "Changing the access list failed. Please try again later.",
                    );
                }
                let Some(reg) = self.channels.get_mut(&channel) else {
                    return;
                };
                let old = reg.role(&account);
                match role {
                    Some(role) => {
                        reg.access.insert(
                            casefold(&account),
                            Access {
                                account: account.clone(),
                                role,
                                added_by: by,
                                added_at: at,
                            },
                        );
                        notice(
                            ctx,
                            user,
                            &format!("{account} is now {} in {channel}.", role.name()),
                        );
                    }
                    None => {
                        reg.access.remove(&casefold(&account));
                        notice(
                            ctx,
                            user,
                            &format!("{account} was removed from the access list of {channel}."),
                        );
                    }
                }
                self.update_ranks(ctx, &channel, &account, old, role);
            }
            Pending::ChanFounder {
                user,
                channel,
                new,
                old,
            } => {
                if let Err(e) = result {
                    ctx.log(format!(
                        "ChanServ: changing the founder of {channel} failed: {e}"
                    ));
                    return notice(
                        ctx,
                        user,
                        "Changing the founder failed. Please try again later.",
                    );
                }
                let Some(reg) = self.channels.get_mut(&channel) else {
                    return;
                };
                reg.founder = new.clone();
                for (account, role) in [(&new, Role::Owner), (&old, Role::Admin)] {
                    reg.access.insert(
                        casefold(account),
                        Access {
                            account: account.clone(),
                            role,
                            added_by: old.clone(),
                            added_at: ctx.now().unix(),
                        },
                    );
                }
                ctx.log(format!("ChanServ: {channel} handed from {old} to {new}"));
                notice(
                    ctx,
                    user,
                    &format!("{new} is now the founder of {channel}; you are admin."),
                );
                self.update_ranks(ctx, &channel, &old, Some(Role::Owner), Some(Role::Admin));
                self.update_ranks(ctx, &channel, &new, None, Some(Role::Owner));
            }
            Pending::ChanDrop { user, channel } => {
                if let Err(e) = result {
                    ctx.log(format!("ChanServ: dropping {channel} failed: {e}"));
                    return notice(
                        ctx,
                        user,
                        "Dropping the channel failed. Please try again later.",
                    );
                }
                self.channels.remove(&channel);
                ctx.set_registered(&channel, false);
                ctx.log(format!("ChanServ: {channel} dropped"));
                notice(ctx, user, &format!("{channel} is no longer registered."));
            }
            _ => {}
        }
    }

    // ---- ranks ----

    /// Give `user` the rank its account's role brings in `channel`.
    pub(crate) fn give_ranks(&mut self, ctx: &mut Ctx, user: UserId, channel: &str) {
        let Some(account) = self.account_of(user) else {
            return;
        };
        let Some(role) = self.channels.get(channel).and_then(|c| c.role(account)) else {
            return;
        };
        ctx.set_rank(Some(CHANSERV), channel, user, role.letter(), true);
    }

    /// After logging in: the ranks in every registered channel the user is
    /// in already.
    pub(crate) fn give_ranks_everywhere(&mut self, ctx: &mut Ctx, user: UserId) {
        for channel in ctx.user_channels(user) {
            self.give_ranks(ctx, user, &channel);
        }
    }

    /// An account's role changed: adjust the ranks of those logged in to
    /// it and in the channel now.
    fn update_ranks(
        &mut self,
        ctx: &mut Ctx,
        channel: &str,
        account: &str,
        old: Option<Role>,
        new: Option<Role>,
    ) {
        let Some(info) = ctx.channel(channel) else {
            return;
        };
        let users: Vec<UserId> = info
            .members
            .iter()
            .map(|(u, _)| *u)
            .filter(|u| {
                self.account_of(*u)
                    .is_some_and(|a| casefold(a) == casefold(account))
            })
            .collect();
        for u in users {
            if let Some(old) = old
                && Some(old) != new
            {
                ctx.set_rank(Some(CHANSERV), channel, u, old.letter(), false);
            }
            if let Some(new) = new {
                ctx.set_rank(Some(CHANSERV), channel, u, new.letter(), true);
            }
        }
    }

    // ---- saved state ----

    pub(crate) fn chan_template(&self, channel: &str) -> Option<ChannelState> {
        self.channels.get(channel).map(|c| c.state.clone())
    }

    /// A registered channel's topic, modes or bans changed: remember them.
    pub(crate) fn chan_changed(&mut self, ctx: &mut Ctx, channel: &str) {
        let Some(info) = ctx.channel(channel) else {
            return;
        };
        let Some(reg) = self.channels.get_mut(channel) else {
            return;
        };
        reg.state = info.state;
        self.store
            .save_channel_state(&reg.name, state_to_store(&reg.state));
    }
}

fn help(ctx: &mut Ctx, user: UserId, topic: Option<&str>) {
    match topic {
        Some(topic) => match HELP.iter().find(|(c, ..)| c.eq_ignore_ascii_case(topic)) {
            Some((_, usage, text)) => {
                notice(ctx, user, &format!("Syntax: {usage}"));
                notice(ctx, user, text);
            }
            None => notice(ctx, user, &format!("No help for {topic}.")),
        },
        None => {
            notice(ctx, user, "ChanServ keeps registered channels. Commands:");
            for (_, usage, text) in HELP {
                notice(ctx, user, &format!("{usage}: {text}"));
            }
        }
    }
}

fn syntax(ctx: &mut Ctx, user: UserId, command: &str) {
    if let Some((_, usage, _)) = HELP.iter().find(|(c, ..)| *c == command) {
        notice(ctx, user, &format!("Syntax: {usage}"));
    }
}
