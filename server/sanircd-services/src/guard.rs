//! Nick protection: someone using a registered nick without being logged in
//! to its account is warned, and renamed to `Guest<n>` if they don't log in
//! in time.

use sanircd_core::{Ctx, UserId, casefold};

use crate::{Services, notice};

impl Services {
    /// After registration and every nick change.
    pub(crate) fn guard(&mut self, ctx: &mut Ctx, user: UserId) {
        let Some(info) = ctx.user(user) else {
            return;
        };
        if info.pseudo || !info.registered || self.accounts.get(&info.nick).is_none() {
            return;
        }
        if self.owns(user, &info.nick) {
            return;
        }
        let token = self.next_token;
        self.next_token += 1;
        self.guards.insert(token, (user, info.nick.clone()));
        let secs = self.config.guard_delay.as_secs();
        notice(
            ctx,
            user,
            &format!(
                "This nick is registered. If it is yours, log in within {secs} seconds \
                 (/msg NickServ IDENTIFY <password>), or you will be renamed."
            ),
        );
        ctx.schedule(self.config.guard_delay, token);
    }

    /// The grace period is over: rename, unless the user logged in, changed
    /// nick, or the account is gone.
    pub(crate) fn guard_due(&mut self, ctx: &mut Ctx, token: u64) {
        let Some((user, nick)) = self.guards.remove(&token) else {
            return;
        };
        let Some(info) = ctx.user(user) else {
            return;
        };
        if casefold(&info.nick) != casefold(&nick)
            || self.owns(user, &nick)
            || self.accounts.get(&nick).is_none()
        {
            return;
        }
        // A Guest nick someone already has is skipped.
        for _ in 0..100 {
            let guest = format!("Guest{}", self.next_guest);
            self.next_guest += 1;
            if ctx.force_nick(user, &guest) {
                notice(
                    ctx,
                    user,
                    &format!("{nick} is registered to someone else. You are now {guest}."),
                );
                return;
            }
        }
    }

    /// Whether `user` is logged in to the account named `nick`.
    fn owns(&self, user: UserId, nick: &str) -> bool {
        self.account_of(user)
            .is_some_and(|a| casefold(a) == casefold(nick))
    }
}
