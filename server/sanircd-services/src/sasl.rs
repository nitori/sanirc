//! SASL (`AUTHENTICATE`), per connection: PLAIN (account and password) and
//! EXTERNAL (the TLS client certificate's fingerprint, added with NickServ
//! CERT ADD).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sanircd_core::proto::numeric::*;
use sanircd_core::{Ctx, SessionId, UserId, casefold};

use crate::{LoginVia, Services};

/// Clients send base64 in chunks of this many bytes; a shorter one ends it.
const CHUNK: usize = 400;
/// More base64 than this is refused (`905`).
const MAX_LEN: usize = 1600;
/// The mechanisms, for `908` and the `sasl` cap's value.
pub const MECHANISMS: &str = "PLAIN,EXTERNAL";
/// The same with client certificates turned off (`max_certs = 0`).
pub const MECHANISMS_NO_CERTS: &str = "PLAIN";

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Sasl {
    #[default]
    Idle,
    /// `AUTHENTICATE PLAIN` was accepted; collecting the base64 payload.
    Plain(String),
    /// `AUTHENTICATE EXTERNAL` was accepted; collecting the (optional)
    /// authorization identity.
    External(String),
    /// The password is being checked (a job).
    Verifying,
}

impl Services {
    /// The mechanisms offered: EXTERNAL only while client certificates are on.
    pub(crate) fn mechanisms(&self) -> &'static str {
        if self.certs_enabled() {
            MECHANISMS
        } else {
            MECHANISMS_NO_CERTS
        }
    }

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
                } else if arg.eq_ignore_ascii_case("EXTERNAL") && self.certs_enabled() {
                    self.state(session).sasl = Sasl::External(String::new());
                    ctx.send(session, None, "AUTHENTICATE", ["+"]);
                } else {
                    ctx.numeric(
                        session,
                        RPL_SASLMECHS,
                        [self.mechanisms(), "are available SASL mechanisms"],
                    );
                    ctx.numeric(session, ERR_SASLFAIL, ["SASL authentication failed"]);
                }
            }
            Sasl::Plain(payload) => {
                if let Some(payload) = self.collect(ctx, session, payload, arg, Sasl::Plain) {
                    self.sasl_plain(ctx, session, user, &payload);
                }
            }
            Sasl::External(payload) => {
                if let Some(payload) = self.collect(ctx, session, payload, arg, Sasl::External) {
                    self.sasl_external(ctx, session, user, &payload);
                }
            }
            // Nothing more to say while the password is checked.
            Sasl::Verifying => self.state(session).sasl = Sasl::Verifying,
        }
    }

    /// Add a chunk to the payload. The whole payload once a chunk shorter
    /// than [`CHUNK`] (or `+`) ends it; `None` while more is to come (the
    /// state is put back with `again`) or when it got too long (`905`).
    fn collect(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        mut payload: String,
        arg: &str,
        again: fn(String) -> Sasl,
    ) -> Option<String> {
        if arg != "+" {
            payload.push_str(arg);
        }
        if payload.len() > MAX_LEN {
            ctx.numeric(session, ERR_SASLTOOLONG, ["SASL message too long"]);
            None
        } else if arg.len() == CHUNK {
            self.state(session).sasl = again(payload);
            None
        } else {
            Some(payload)
        }
    }

    /// EXTERNAL: the account the connection's client certificate is on. An
    /// authorization identity, if given, must name that account.
    fn sasl_external(&mut self, ctx: &mut Ctx, session: SessionId, user: UserId, payload: &str) {
        let authzid = if payload.is_empty() {
            Some(String::new())
        } else {
            STANDARD
                .decode(payload)
                .ok()
                .and_then(|raw| String::from_utf8(raw).ok())
        };
        let account = ctx
            .session_certfp(session)
            .and_then(|fp| self.accounts.by_cert(&fp))
            .map(|a| a.name.clone());
        match (authzid, account) {
            (Some(authzid), Some(name))
                if authzid.is_empty() || casefold(&authzid) == casefold(&name) =>
            {
                self.log_in(ctx, session, user, &name);
                ctx.numeric(session, RPL_SASLSUCCESS, ["SASL authentication successful"]);
            }
            _ => {
                ctx.numeric(session, ERR_SASLFAIL, ["SASL authentication failed"]);
                self.fail(ctx, session);
            }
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
