//! The IRCv3 `REGISTER` command (`draft/account-registration`), also
//! before connection registration (`before-connect`). The account name is
//! the nick (no `custom-account-name`); no email is asked for.

use sanircd_core::{Ctx, SessionId, casefold};

use crate::{Services, Via};

impl Services {
    pub(crate) fn register_command(&mut self, ctx: &mut Ctx, session: SessionId, p: &[String]) {
        let Some(user) = ctx.session_user(session) else {
            return;
        };
        let Some(info) = ctx.user(user) else {
            return;
        };
        let fail = |ctx: &mut Ctx, code: &str, account: &str, text: &str| {
            ctx.send(session, None, "FAIL", ["REGISTER", code, account, text]);
        };
        let (account, password) = (p[0].as_str(), p[2].as_str());
        if info.nick == "*" {
            fail(ctx, "NEED_NICK", "*", "Choose a nick before registering");
            return;
        }
        let name = if account == "*" {
            info.nick.as_str()
        } else {
            account
        };
        if casefold(name) != casefold(&info.nick) {
            fail(
                ctx,
                "ACCOUNT_NAME_MUST_BE_NICK",
                name,
                "Your account name must be your nick",
            );
            return;
        }
        if !ctx.valid_nick(name) {
            fail(
                ctx,
                "BAD_ACCOUNT_NAME",
                name,
                "That is not a valid account name",
            );
            return;
        }
        if self.account_of(user).is_some() {
            fail(
                ctx,
                "ALREADY_AUTHENTICATED",
                name,
                "You are already logged in",
            );
            return;
        }
        if self.accounts.taken(name) {
            fail(ctx, "ACCOUNT_EXISTS", name, "Account already exists");
            return;
        }
        if password.chars().count() < self.config.min_password_len {
            let text = format!(
                "Passwords must be at least {} characters long",
                self.config.min_password_len
            );
            fail(ctx, "WEAK_PASSWORD", name, &text);
            return;
        }
        let name = name.to_string();
        self.accounts.reserve(&name);
        self.start_register(ctx, session, user, &name, password, Via::Command);
    }
}
