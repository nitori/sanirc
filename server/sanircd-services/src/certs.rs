//! `/msg NickServ CERT ADD|DEL|LIST`: the client certificate fingerprints
//! (CertFP) that log in to an account with SASL EXTERNAL. Without a
//! fingerprint, ADD and DEL use the one of the connection the command came
//! from. Each fingerprint belongs to one account.

use sanircd_core::{Ctx, SessionId, UserId};
use sanircd_store::StoreError;

use crate::nickserv::syntax;
use crate::{Outcome, Pending, Services, notice};

/// A fingerprint as typed: colons (`AB:CD:…`) and case don't matter. `None`
/// unless it is a SHA-256 (64 hex digits).
pub(crate) fn normalize(input: &str) -> Option<String> {
    let fp: String = input
        .chars()
        .filter(|&c| c != ':')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (fp.len() == 64 && fp.bytes().all(|b| b.is_ascii_hexdigit())).then_some(fp)
}

impl Services {
    /// Client certificates are on (`max_certs` > 0): CERT and SASL EXTERNAL.
    pub(crate) fn certs_enabled(&self) -> bool {
        self.config.max_certs > 0
    }

    pub(crate) fn ns_cert(
        &mut self,
        ctx: &mut Ctx,
        session: SessionId,
        user: UserId,
        args: &[&str],
    ) {
        if !self.certs_enabled() {
            return notice(
                ctx,
                user,
                "Client certificates are turned off on this server.",
            );
        }
        let (sub, given) = match args {
            [sub] => (sub.to_ascii_uppercase(), None),
            [sub, fp] => (sub.to_ascii_uppercase(), Some(*fp)),
            _ => return syntax(ctx, user, "CERT"),
        };
        if !matches!(sub.as_str(), "ADD" | "DEL" | "LIST") || (sub == "LIST" && given.is_some()) {
            return syntax(ctx, user, "CERT");
        }
        let Some(name) = self.account_of(user).map(String::from) else {
            return notice(
                ctx,
                user,
                "You must be logged in to manage your certificates.",
            );
        };
        if sub == "LIST" {
            return self.cert_list(ctx, session, user, &name);
        }
        let fingerprint = match given {
            Some(text) => match normalize(text) {
                Some(fp) => fp,
                None => {
                    let text = format!(
                        "{text} is not a certificate fingerprint (SHA-256, 64 hex digits)."
                    );
                    return notice(ctx, user, &text);
                }
            },
            None => match ctx.session_certfp(session) {
                Some(fp) => fp,
                None => {
                    return notice(
                        ctx,
                        user,
                        "This connection has no client certificate. Connect with one, or give \
                         its fingerprint.",
                    );
                }
            },
        };
        if sub == "ADD" {
            self.cert_add(ctx, user, name, fingerprint);
        } else {
            self.cert_del(ctx, user, name, fingerprint);
        }
    }

    fn cert_list(&mut self, ctx: &mut Ctx, session: SessionId, user: UserId, name: &str) {
        let certs = self
            .accounts
            .get(name)
            .map(|a| a.certs.clone())
            .unwrap_or_default();
        if certs.is_empty() {
            return notice(ctx, user, "Your account has no certificates.");
        }
        let current = ctx.session_certfp(session);
        notice(ctx, user, &format!("Certificates of {name}:"));
        for fp in certs {
            let line = if current.as_deref() == Some(fp.as_str()) {
                format!("{fp} (this connection)")
            } else {
                fp
            };
            notice(ctx, user, &line);
        }
    }

    fn cert_add(&mut self, ctx: &mut Ctx, user: UserId, name: String, fingerprint: String) {
        let Some(account) = self.accounts.get(&name) else {
            return;
        };
        if account.certs.contains(&fingerprint) {
            return notice(ctx, user, "That certificate is on your account already.");
        }
        // Additions still being written count toward the limit too.
        let pending = self
            .jobs
            .values()
            .filter(|p| matches!(p, Pending::Cert { name: n, add: true, .. } if *n == name))
            .count();
        let max = self.config.max_certs;
        if account.certs.len() + pending >= max {
            let text = format!(
                "Your account has the most certificates it can have ({max}). Remove one with \
                 CERT DEL first."
            );
            return notice(ctx, user, &text);
        }
        if !self.accounts.reserve_cert(&fingerprint) {
            return notice(
                ctx,
                user,
                "That certificate is registered to another account.",
            );
        }
        let (store, now) = (self.store.clone(), ctx.now().unix());
        let (target, fp) = (name.clone(), fingerprint.clone());
        let pending = Pending::Cert {
            user,
            name,
            fingerprint,
            add: true,
        };
        self.spawn(ctx, pending, move || {
            Outcome::Stored(store.add_cert(&target, &fp, now))
        });
    }

    fn cert_del(&mut self, ctx: &mut Ctx, user: UserId, name: String, fingerprint: String) {
        let on_account = self
            .accounts
            .get(&name)
            .is_some_and(|a| a.certs.contains(&fingerprint));
        if !on_account {
            return notice(ctx, user, "That certificate is not on your account.");
        }
        let store = self.store.clone();
        let (target, fp) = (name.clone(), fingerprint.clone());
        let pending = Pending::Cert {
            user,
            name,
            fingerprint,
            add: false,
        };
        self.spawn(ctx, pending, move || {
            Outcome::Stored(store.remove_cert(&target, &fp))
        });
    }

    /// A CERT ADD or DEL is on disk (or failed).
    pub(crate) fn cert_stored(
        &mut self,
        ctx: &mut Ctx,
        user: UserId,
        name: &str,
        fingerprint: &str,
        add: bool,
        result: Result<(), StoreError>,
    ) {
        let text = match (add, result) {
            (true, Ok(())) => {
                self.accounts.add_cert(name, fingerprint);
                ctx.log(format!(
                    "NickServ: certificate {fingerprint} added to {name}"
                ));
                format!(
                    "Certificate {fingerprint} added to your account. It can log in with SASL \
                     EXTERNAL now."
                )
            }
            (false, Ok(())) => {
                self.accounts.remove_cert(name, fingerprint);
                ctx.log(format!(
                    "NickServ: certificate {fingerprint} removed from {name}"
                ));
                format!("Certificate {fingerprint} removed from your account.")
            }
            (true, Err(StoreError::Exists)) => {
                self.accounts.release_cert(fingerprint);
                "That certificate is registered to another account.".into()
            }
            (false, Err(StoreError::NotFound)) => "That certificate is not on your account.".into(),
            (add, Err(e)) => {
                if add {
                    self.accounts.release_cert(fingerprint);
                }
                ctx.log(format!("NickServ: CERT for {name} failed: {e}"));
                "That didn't work. Please try again later.".into()
            }
        };
        if ctx.user(user).is_some() {
            notice(ctx, user, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizing() {
        let fp = "ab".repeat(32);
        assert_eq!(normalize(&fp).as_deref(), Some(fp.as_str()));
        let colons = vec!["AB"; 32].join(":");
        assert_eq!(normalize(&colons).as_deref(), Some(fp.as_str()));
        assert_eq!(normalize(&"ab".repeat(31)), None);
        assert_eq!(normalize(&"zz".repeat(32)), None);
        assert_eq!(normalize(""), None);
    }
}
