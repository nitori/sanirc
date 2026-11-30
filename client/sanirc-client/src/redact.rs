//! Hiding secrets in lines that are written to disk or shown in the raw log
//! (`docs/client/protocol/registration-and-auth.md`).
//!
//! Two layers:
//! - [`redact`] recognises commands that carry a password (`PASS`, `OPER`,
//!   `AUTHENTICATE` payloads, NickServ `IDENTIFY`/`REGISTER`/…) and hides
//!   their arguments; it needs no state.
//! - A [`Redactor`] also knows the secrets themselves: the configured
//!   passwords, those seen in such commands, and those NickServ announces
//!   ("Your password is …"). Any occurrence of them is hidden, in any line:
//!   a password typed into the wrong window or sent to a misspelled NickServ
//!   doesn't reach the logs either.

use sanirc_proto::{Message, Source};

const HIDDEN: &[u8] = b"****";

/// Shorter strings aren't treated as secrets: hiding every "abc" would mangle
/// ordinary text, and such passwords don't protect anything anyway.
const MIN_SECRET_LEN: usize = 4;

/// NickServ, `NickServ@services.example`, or a misspelling like `nickserver`.
fn is_nickserv(nick: &[u8]) -> bool {
    let nick = nick.split(|&b| b == b'@').next().unwrap_or_default();
    nick.len() >= 8 && nick[..8].eq_ignore_ascii_case(b"nickserv")
}

fn words(text: &[u8]) -> Vec<&[u8]> {
    text.split(|&b| b == b' ')
        .filter(|w| !w.is_empty())
        .collect()
}

/// A NickServ command with secret arguments: how many leading words to keep,
/// and which word is the password (to remember it).
fn nickserv_secret(words: &[&[u8]]) -> Option<(usize, usize)> {
    let is = |i: usize, name: &str| {
        words
            .get(i)
            .is_some_and(|w| w.eq_ignore_ascii_case(name.as_bytes()))
    };
    let last = words.len().checked_sub(1)?;
    let (keep, password) = if is(0, "REGISTER") {
        // REGISTER <password> <email>
        (1, 1)
    } else if is(0, "SET") && is(1, "PASSWORD") {
        (2, 2)
    } else if [
        "IDENTIFY", "ID", "GHOST", "REGAIN", "RECOVER", "RELEASE", "CONFIRM", "VERIFY", "SETPASS",
    ]
    .iter()
    .any(|c| is(0, c))
    {
        // IDENTIFY [account] <password>, GHOST <nick> <password>, …
        (1, last)
    } else {
        return None;
    };
    (words.len() > keep && password < words.len()).then_some((keep, password))
}

/// The arguments of a NickServ command with secrets, hidden; `None` if `text`
/// isn't one.
fn hide_nickserv_secret(text: &[u8]) -> Option<Vec<u8>> {
    let words = words(text);
    let (keep, _) = nickserv_secret(&words)?;
    let mut out = words[..keep].join(&b' ');
    out.push(b' ');
    out.extend_from_slice(HIDDEN);
    Some(out)
}

/// The NickServ command text of `msg`, if it is one sent to NickServ: the
/// text of a PRIVMSG/NOTICE, or the parameters of `NS`/`NICKSERV`.
fn nickserv_text(msg: &Message) -> Option<Vec<u8>> {
    let p = |i: usize| msg.param(i).unwrap_or_default();
    if (msg.command.is("PRIVMSG") || msg.command.is("NOTICE")) && is_nickserv(p(0)) {
        Some(p(1).to_vec())
    } else if msg.command.is("NICKSERV") || msg.command.is("NS") {
        Some(msg.params.join(&b' '))
    } else {
        None
    }
}

/// Strip CRLF and hide the arguments of commands that carry secrets (`PASS`,
/// `OPER`'s password, `AUTHENTICATE` payloads, NickServ commands with
/// passwords). Works on sent
/// and received lines (`echo-message` sends our own back); tags and the
/// source are kept.
pub fn redact(bytes: &[u8]) -> Vec<u8> {
    let line = bytes.strip_suffix(b"\r\n").unwrap_or(bytes);
    let Ok(mut msg) = Message::parse(line) else {
        return line.to_vec();
    };
    let params = if msg.command.is("PASS") {
        vec![HIDDEN.to_vec()]
    } else if msg.command.is("OPER") && msg.params.len() >= 2 {
        // OPER <name> <password>: the name isn't secret.
        vec![msg.params[0].clone(), HIDDEN.to_vec()]
    } else if msg.command.is("AUTHENTICATE") {
        const MECHANISMS: &[&[u8]] = &[
            b"PLAIN",
            b"EXTERNAL",
            b"SCRAM-SHA-1",
            b"SCRAM-SHA-256",
            b"SCRAM-SHA-512",
        ];
        let p = msg.param(0).unwrap_or_default();
        if p == b"+" || p == b"*" || MECHANISMS.contains(&p) {
            return line.to_vec();
        }
        vec![HIDDEN.to_vec()]
    } else if msg.command.is("NICKSERV") || msg.command.is("NS") {
        let Some(text) = hide_nickserv_secret(&msg.params.join(&b' ')) else {
            return line.to_vec();
        };
        text.split(|&b| b == b' ').map(<[u8]>::to_vec).collect()
    } else if let Some(text) = nickserv_text(&msg).and_then(|t| hide_nickserv_secret(&t)) {
        vec![msg.param(0).unwrap_or_default().to_vec(), text]
    } else {
        return line.to_vec();
    };
    msg.params = params;
    match msg.encode() {
        Ok(mut out) => {
            out.truncate(out.len().saturating_sub(2));
            out
        }
        // Can't happen for a line that parsed; never leak the secret anyway.
        Err(_) => format!("{} ****", msg.command).into_bytes(),
    }
}

/// Hides secrets in the lines of one connection; see the module docs.
#[derive(Clone, Default)]
pub struct Redactor {
    secrets: Vec<Vec<u8>>,
}

// Never print the secrets, not even in debug output.
impl std::fmt::Debug for Redactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Redactor({} secrets)", self.secrets.len())
    }
}

impl Redactor {
    /// Starting with the secrets known in advance (configured passwords).
    pub fn new<S: AsRef<[u8]>>(known: impl IntoIterator<Item = S>) -> Self {
        let mut r = Self::default();
        for s in known {
            r.learn(s.as_ref());
        }
        r
    }

    /// Hide `secret` wherever it appears from now on.
    pub fn learn(&mut self, secret: &[u8]) {
        if secret.len() >= MIN_SECRET_LEN && !self.secrets.iter().any(|s| s == secret) {
            self.secrets.push(secret.to_vec());
            // Longest first, so a secret containing another is hidden whole.
            self.secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        }
    }

    /// A line we send: remember the password it carries, then hide secrets.
    pub fn outgoing(&mut self, bytes: &[u8]) -> Vec<u8> {
        let line = bytes.strip_suffix(b"\r\n").unwrap_or(bytes);
        if let Ok(msg) = Message::parse(line) {
            if msg.command.is("PASS") {
                let pass = msg.param(0).unwrap_or_default().to_vec();
                self.learn(&pass);
            } else if msg.command.is("OPER") {
                let pass = msg.param(1).unwrap_or_default().to_vec();
                self.learn(&pass);
            } else if let Some(text) = nickserv_text(&msg) {
                let words = words(&text);
                if let Some((_, i)) = nickserv_secret(&words) {
                    let password = words[i].to_vec();
                    self.learn(&password);
                }
            }
        }
        self.redact(line)
    }

    /// A line we receive: remember a password NickServ announces ("Your
    /// password is X"), then hide secrets.
    pub fn incoming(&mut self, bytes: &[u8]) -> Vec<u8> {
        let line = bytes.strip_suffix(b"\r\n").unwrap_or(bytes);
        if let Ok(msg) = Message::parse(line)
            && msg
                .source
                .as_ref()
                .map(Source::nick)
                .is_some_and(is_nickserv)
            && let Some(text) = msg.params.last()
        {
            let lower = text.to_ascii_lowercase();
            let marker = b"password is ";
            if let Some(at) = lower.windows(marker.len()).position(|w| w == marker) {
                let rest = &text[at + marker.len()..];
                let word = rest.split(|&b| b == b' ').next().unwrap_or_default();
                // Formatting codes and sentence punctuation around it.
                let word: Vec<u8> = word
                    .iter()
                    .copied()
                    .filter(|&b| !matches!(b, 0x02 | 0x1d | 0x1f | 0x16 | 0x0f))
                    .collect();
                let word = word
                    .strip_suffix(b".")
                    .or_else(|| word.strip_suffix(b","))
                    .unwrap_or(&word)
                    .to_vec();
                self.learn(&word);
            }
        }
        self.redact(line)
    }

    /// Hide secrets in `bytes` without learning from it.
    pub fn redact(&self, bytes: &[u8]) -> Vec<u8> {
        let mut out = redact(bytes);
        for secret in &self.secrets {
            out = replace_all(&out, secret, HIDDEN);
        }
        out
    }
}

fn replace_all(haystack: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(with);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(b: Vec<u8>) -> String {
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn commands_with_secrets() {
        assert_eq!(redact(b"PASS hunter2\r\n"), b"PASS ****".to_vec());
        assert_eq!(
            redact(b"OPER admin hunter2\r\n"),
            b"OPER admin ****".to_vec()
        );
        // No password: nothing to hide.
        assert_eq!(redact(b"OPER :admin\r\n"), b"OPER :admin".to_vec());
        assert_eq!(
            redact(b"AUTHENTICATE PLAIN\r\n"),
            b"AUTHENTICATE PLAIN".to_vec()
        );
        assert_eq!(
            redact(b"AUTHENTICATE dXNlcgB1c2Vy\r\n"),
            b"AUTHENTICATE ****".to_vec()
        );
        for (input, expected) in [
            (
                "PRIVMSG NickServ :identify secret",
                "PRIVMSG NickServ :identify ****",
            ),
            ("NS IDENTIFY secret", "NS IDENTIFY ****"),
            (
                "PRIVMSG NickServ :REGISTER hunter2 me@example.org",
                "PRIVMSG NickServ :REGISTER ****",
            ),
            (
                "PRIVMSG nickserv :set password hunter2",
                "PRIVMSG nickserv :set password ****",
            ),
            (
                "PRIVMSG NickServ@services.libera.chat :GHOST me hunter2",
                "PRIVMSG NickServ@services.libera.chat :GHOST ****",
            ),
            // A misspelled NickServ still gets a secret.
            (
                "PRIVMSG nickserver :identify hunter2",
                "PRIVMSG nickserver :identify ****",
            ),
            ("NS REGAIN me hunter2", "NS REGAIN ****"),
            ("NICKSERV ID hunter2", "NICKSERV ID ****"),
            // Not secret: kept as they are.
            (
                "PRIVMSG nickserv :help register",
                "PRIVMSG nickserv :help register",
            ),
            ("PRIVMSG nickserv :register", "PRIVMSG nickserv :register"),
            (
                "PRIVMSG #chan :identify yourself",
                "PRIVMSG #chan :identify yourself",
            ),
            ("PRIVMSG #c :hi", "PRIVMSG #c :hi"),
        ] {
            assert_eq!(s(redact(input.as_bytes())), expected, "{input}");
        }
        // An echo of our own IDENTIFY keeps its tags and source.
        assert_eq!(
            s(redact(
                b"@time=2026-01-01T00:00:00Z :me!u@h PRIVMSG NickServ :IDENTIFY acct pw"
            )),
            "@time=2026-01-01T00:00:00Z :me!u@h PRIVMSG NickServ :IDENTIFY ****"
        );
    }

    #[test]
    fn known_secrets_are_hidden_anywhere() {
        let r = Redactor::new(["hunter2", "pw"]);
        assert_eq!(
            s(r.redact(b"PRIVMSG #chan :oops hunter2 wrong window")),
            "PRIVMSG #chan :oops **** wrong window"
        );
        // Too short to be treated as a secret.
        assert_eq!(s(r.redact(b"PRIVMSG #chan :pw")), "PRIVMSG #chan :pw");
    }

    #[test]
    fn learns_from_what_is_sent() {
        let mut r = Redactor::default();
        assert_eq!(
            s(r.outgoing(b"PRIVMSG NickServ :REGISTER s3cret me@example.org\r\n")),
            "PRIVMSG NickServ :REGISTER ****"
        );
        // The password, not the e-mail address.
        assert_eq!(
            s(r.redact(b"PRIVMSG #c :s3cret me@example.org")),
            "PRIVMSG #c :**** me@example.org"
        );
        r.outgoing(b"PRIVMSG NickServ :IDENTIFY acct other1");
        assert_eq!(s(r.redact(b"PRIVMSG #c :other1")), "PRIVMSG #c :****");
        r.outgoing(b"PASS serverpw");
        assert_eq!(s(r.redact(b"PRIVMSG #c :serverpw")), "PRIVMSG #c :****");
        assert_eq!(s(r.outgoing(b"OPER admin operpw1\r\n")), "OPER admin ****");
        assert_eq!(s(r.redact(b"PRIVMSG #c :operpw1")), "PRIVMSG #c :****");
    }

    #[test]
    fn learns_passwords_nickserv_announces() {
        let mut r = Redactor::default();
        let notice = b":NickServ!services@euirc.net NOTICE sani :Your password is JW59abc - remember this for later use.";
        assert_eq!(
            s(r.incoming(notice)),
            ":NickServ!services@euirc.net NOTICE sani :Your password is **** - remember this for later use."
        );
        // Also with formatting and a full stop.
        r.incoming(b":NickServ!s@x NOTICE me :Your password is \x02Zq9wert\x02.");
        assert_eq!(s(r.redact(b"PRIVMSG #c :Zq9wert")), "PRIVMSG #c :****");
        // Others can't make us hide words.
        r.incoming(b":mallory!m@x PRIVMSG me :your password is hello");
        assert_eq!(s(r.redact(b"PRIVMSG #c :hello")), "PRIVMSG #c :hello");
    }
}
