//! SASL PLAIN (`AUTHENTICATE`), per connection.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sanircd_core::proto::numeric::*;
use sanircd_core::{Ctx, SessionId, UserId, casefold};

use crate::{LoginVia, Services};

/// Clients send base64 in chunks of this many bytes; a shorter one ends it.
const CHUNK: usize = 400;
/// More base64 than this is refused (`905`).
const MAX_LEN: usize = 1600;

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Sasl {
    #[default]
    Idle,
    /// `AUTHENTICATE PLAIN` was accepted; collecting the base64 payload.
    Plain(String),
    /// The password is being checked (a job).
    Verifying,
}

impl Services {
    pub(crate) fn authenticate(&mut self, ctx: &mut Ctx, session: SessionId, arg: &str) {
        let Some(user) = ctx.session_user(session) else {
            return;
        };
        if self.account_of(user).is_some() {
            ctx.numeric(
                session,
                ERR_SASLALREADY,
                ["You have already authenticated using SASL"],
            );
            return;
        }
        if arg == "*" {
            self.state(session).sasl = Sasl::Idle;
            ctx.numeric(session, ERR_SASLABORTED, ["SASL authentication aborted"]);
            return;
        }
        match std::mem::take(&mut self.state(session).sasl) {
            Sasl::Idle => {
                if arg.eq_ignore_ascii_case("PLAIN") {
                    self.state(session).sasl = Sasl::Plain(String::new());
                    ctx.send(session, None, "AUTHENTICATE", ["+"]);
                } else {
                    ctx.numeric(
                        session,
                        RPL_SASLMECHS,
                        ["PLAIN", "are available SASL mechanisms"],
                    );
                    ctx.numeric(session, ERR_SASLFAIL, ["SASL authentication failed"]);
                }
            }
            Sasl::Plain(mut payload) => {
                if arg != "+" {
                    payload.push_str(arg);
                }
                if payload.len() > MAX_LEN {
                    ctx.numeric(session, ERR_SASLTOOLONG, ["SASL message too long"]);
                } else if arg.len() == CHUNK {
                    self.state(session).sasl = Sasl::Plain(payload);
                } else {
                    self.sasl_plain(ctx, session, user, &payload);
                }
            }
            // Nothing more to say while the password is checked.
            Sasl::Verifying => self.state(session).sasl = Sasl::Verifying,
        }
    }

    fn sasl_plain(&mut self, ctx: &mut Ctx, session: SessionId, user: UserId, payload: &str) {
        let parsed = decode(payload).filter(|(authzid, authcid, _)| {
            authzid.is_empty() || casefold(authzid) == casefold(authcid)
        });
        let Some((_, authcid, password)) = parsed else {
            ctx.numeric(session, ERR_SASLFAIL, ["SASL authentication failed"]);
            self.fail(ctx, session);
            return;
        };
        if self.accounts.get(&authcid).is_none() {
            ctx.numeric(session, ERR_SASLFAIL, ["SASL authentication failed"]);
            self.fail(ctx, session);
            return;
        }
        self.state(session).sasl = Sasl::Verifying;
        self.start_login(ctx, session, user, &authcid, &password, LoginVia::Sasl);
    }

    /// The SASL password check finished (ignored if aborted meanwhile).
    pub(crate) fn sasl_checked(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        user: UserId,
        name: &str,
        ok: bool,
    ) {
        if self.state(session).sasl != Sasl::Verifying {
            return;
        }
        self.state(session).sasl = Sasl::Idle;
        if ok {
            self.log_in(ctx, session, user, name);
            ctx.numeric(session, RPL_SASLSUCCESS, ["SASL authentication successful"]);
        } else {
            ctx.numeric(session, ERR_SASLFAIL, ["SASL authentication failed"]);
            self.fail(ctx, session);
        }
    }

    /// `CAP END` in the middle of SASL aborts it.
    pub(crate) fn sasl_cap_end(&mut self, ctx: &mut Ctx, session: SessionId) {
        if let Some(state) = self.sessions.get_mut(&session)
            && state.sasl != Sasl::Idle
        {
            state.sasl = Sasl::Idle;
            ctx.numeric(session, ERR_SASLABORTED, ["SASL authentication aborted"]);
        }
    }
}

/// `authzid NUL authcid NUL password`, base64-encoded.
fn decode(payload: &str) -> Option<(String, String, String)> {
    let raw = STANDARD.decode(payload).ok()?;
    let text = String::from_utf8(raw).ok()?;
    let mut parts = text.splitn(3, '\0');
    let (authzid, authcid, password) = (parts.next()?, parts.next()?, parts.next()?);
    (!authcid.is_empty()).then(|| (authzid.into(), authcid.into(), password.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoding() {
        let b64 = STANDARD.encode("\0alice\0secret pw");
        assert_eq!(
            decode(&b64),
            Some(("".into(), "alice".into(), "secret pw".into()))
        );
        let b64 = STANDARD.encode("alice\0alice\0pw");
        assert_eq!(decode(&b64).unwrap().0, "alice");
        assert_eq!(decode(&STANDARD.encode("\0\0pw")), None);
        assert_eq!(decode(&STANDARD.encode("nonul")), None);
        assert_eq!(decode("!!notbase64"), None);
    }
}
