//! Parsing and serialising IRC messages on raw bytes.

use std::fmt;

use crate::source::Source;
use crate::tags::{InvalidTagKey, Tags};

/// A command verb (upper-cased ASCII) or a three digit numeric reply.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    Verb(String),
    Numeric(u16),
}

impl Command {
    pub fn verb(name: &str) -> Self {
        Command::Verb(name.to_ascii_uppercase())
    }

    pub fn is(&self, name: &str) -> bool {
        matches!(self, Command::Verb(v) if v.eq_ignore_ascii_case(name))
    }

    pub fn numeric(&self) -> Option<u16> {
        match self {
            Command::Numeric(n) => Some(*n),
            Command::Verb(_) => None,
        }
    }

    fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() == 3 && raw.iter().all(u8::is_ascii_digit) {
            let n = raw
                .iter()
                .fold(0u16, |acc, d| acc * 10 + u16::from(d - b'0'));
            return Some(Command::Numeric(n));
        }
        if !raw.is_empty() && raw.iter().all(u8::is_ascii_alphanumeric) {
            let s = std::str::from_utf8(raw).ok()?;
            return Some(Command::Verb(s.to_ascii_uppercase()));
        }
        None
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Command::Verb(v) => f.write_str(v),
            Command::Numeric(n) => write!(f, "{n:03}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub tags: Tags,
    pub source: Option<Source>,
    pub command: Command,
    pub params: Vec<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    Empty,
    MissingCommand,
    InvalidCommand,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Empty => f.write_str("empty message"),
            ParseError::MissingCommand => f.write_str("missing command"),
            ParseError::InvalidCommand => f.write_str("invalid command"),
        }
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodeError {
    /// CR, LF or NUL in a parameter or source — would allow command injection.
    ForbiddenByte,
    /// A parameter other than the last is empty, contains a space or starts with `:`.
    InvalidMiddleParam(usize),
    InvalidSource,
    InvalidCommand,
    InvalidTagKey(String),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::ForbiddenByte => f.write_str("CR, LF or NUL in message"),
            EncodeError::InvalidMiddleParam(i) => {
                write!(f, "parameter {i} cannot be a middle parameter")
            }
            EncodeError::InvalidSource => f.write_str("invalid source"),
            EncodeError::InvalidCommand => f.write_str("invalid command"),
            EncodeError::InvalidTagKey(k) => write!(f, "invalid tag key {k:?}"),
        }
    }
}

impl std::error::Error for EncodeError {}

impl From<InvalidTagKey> for EncodeError {
    fn from(e: InvalidTagKey) -> Self {
        EncodeError::InvalidTagKey(e.0)
    }
}

impl Message {
    pub fn new<P, I>(command: &str, params: I) -> Self
    where
        P: Into<Vec<u8>>,
        I: IntoIterator<Item = P>,
    {
        Self {
            tags: Tags::new(),
            source: None,
            command: Command::verb(command),
            params: params.into_iter().map(Into::into).collect(),
        }
    }

    pub fn param(&self, i: usize) -> Option<&[u8]> {
        self.params.get(i).map(Vec::as_slice)
    }

    /// Parse one line. A trailing CR/LF is tolerated. Never panics.
    pub fn parse(line: &[u8]) -> Result<Self, ParseError> {
        let mut rest = trim_end_crlf(line);
        rest = skip_spaces(rest);
        if rest.is_empty() {
            return Err(ParseError::Empty);
        }

        let mut tags = Tags::new();
        if let Some(after) = rest.strip_prefix(b"@") {
            let (raw, r) = split_token(after);
            tags = Tags::parse(raw);
            rest = skip_spaces(r);
        }

        let mut source = None;
        if let Some(after) = rest.strip_prefix(b":") {
            let (raw, r) = split_token(after);
            if !raw.is_empty() {
                source = Some(Source::new(raw));
            }
            rest = skip_spaces(r);
        }

        let (cmd, r) = split_token(rest);
        if cmd.is_empty() {
            return Err(ParseError::MissingCommand);
        }
        let command = Command::parse(cmd).ok_or(ParseError::InvalidCommand)?;
        rest = r;

        let mut params = Vec::new();
        loop {
            rest = skip_spaces(rest);
            if rest.is_empty() {
                break;
            }
            if let Some(trailing) = rest.strip_prefix(b":") {
                params.push(trailing.to_vec());
                break;
            }
            let (p, r) = split_token(rest);
            params.push(p.to_vec());
            rest = r;
        }

        Ok(Self {
            tags,
            source,
            command,
            params,
        })
    }

    /// Serialise, including the trailing CRLF.
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        let mut out = Vec::with_capacity(64);
        if !self.tags.is_empty() {
            out.push(b'@');
            out.extend_from_slice(&self.tags.encode()?);
            out.push(b' ');
        }
        if let Some(src) = &self.source {
            let raw = src.raw();
            if raw.is_empty() || raw.iter().any(|&b| b == b' ' || is_forbidden(b)) {
                return Err(EncodeError::InvalidSource);
            }
            out.push(b':');
            out.extend_from_slice(raw);
            out.push(b' ');
        }
        match &self.command {
            Command::Verb(v) => {
                if v.is_empty() || !v.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Err(EncodeError::InvalidCommand);
                }
                out.extend_from_slice(v.as_bytes());
            }
            Command::Numeric(n) => {
                if *n > 999 {
                    return Err(EncodeError::InvalidCommand);
                }
                out.extend_from_slice(format!("{n:03}").as_bytes());
            }
        }
        let last = self.params.len().saturating_sub(1);
        for (i, p) in self.params.iter().enumerate() {
            if p.iter().any(|&b| is_forbidden(b)) {
                return Err(EncodeError::ForbiddenByte);
            }
            let needs_trailing = p.is_empty() || p.contains(&b' ') || p.starts_with(b":");
            out.push(b' ');
            if needs_trailing {
                if i != last {
                    return Err(EncodeError::InvalidMiddleParam(i));
                }
                out.push(b':');
            }
            out.extend_from_slice(p);
        }
        out.extend_from_slice(b"\r\n");
        Ok(out)
    }
}

fn is_forbidden(b: u8) -> bool {
    matches!(b, b'\r' | b'\n' | b'\0')
}

fn trim_end_crlf(mut s: &[u8]) -> &[u8] {
    while let [rest @ .., b'\r' | b'\n'] = s {
        s = rest;
    }
    s
}

fn skip_spaces(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&b| b == b' ').count();
    &s[n..]
}

fn split_token(s: &[u8]) -> (&[u8], &[u8]) {
    match s.iter().position(|&b| b == b' ') {
        Some(p) => (&s[..p], &s[p..]),
        None => (s, &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Message {
        Message::parse(s.as_bytes()).unwrap()
    }

    #[test]
    fn parse_full() {
        let m = p("@time=2024-01-01T00:00:00Z;msgid=abc :nick!u@h PRIVMSG #chan :hello world\r\n");
        assert_eq!(m.tags.get("msgid"), Some("abc"));
        assert_eq!(m.source.as_ref().unwrap().nick(), b"nick");
        assert!(m.command.is("privmsg"));
        assert_eq!(m.params, vec![b"#chan".to_vec(), b"hello world".to_vec()]);
    }

    #[test]
    fn parse_numeric_and_empty_trailing() {
        let m = p(":srv 001 me :");
        assert_eq!(m.command, Command::Numeric(1));
        assert_eq!(m.params, vec![b"me".to_vec(), Vec::new()]);
    }

    #[test]
    fn parse_lenient_spacing_and_bytes() {
        let m = p("  PRIVMSG   #c   :caf\u{e9}");
        assert_eq!(m.params[1], "caf\u{e9}".as_bytes());
        let latin1 = Message::parse(b"PRIVMSG #c :caf\xe9").unwrap();
        assert_eq!(latin1.params[1], b"caf\xe9".to_vec());
    }

    #[test]
    fn parse_errors() {
        assert_eq!(Message::parse(b""), Err(ParseError::Empty));
        assert_eq!(Message::parse(b"\r\n"), Err(ParseError::Empty));
        assert_eq!(Message::parse(b":src"), Err(ParseError::MissingCommand));
        assert_eq!(
            Message::parse(b"PRIV-MSG x"),
            Err(ParseError::InvalidCommand)
        );
    }

    #[test]
    fn encode_trailing_rules() {
        let m = Message::new("PRIVMSG", ["#c", "hi there"]);
        assert_eq!(m.encode().unwrap(), b"PRIVMSG #c :hi there\r\n".to_vec());
        let m = Message::new("NICK", ["alice"]);
        assert_eq!(m.encode().unwrap(), b"NICK alice\r\n".to_vec());
        let m = Message::new("PRIVMSG", ["#c", ":)"]);
        assert_eq!(m.encode().unwrap(), b"PRIVMSG #c ::)\r\n".to_vec());
        let m = Message::new("TOPIC", ["#c", ""]);
        assert_eq!(m.encode().unwrap(), b"TOPIC #c :\r\n".to_vec());
    }

    #[test]
    fn encode_rejects_injection() {
        let m = Message::new("PRIVMSG", ["#c", "hi\r\nQUIT :pwned"]);
        assert_eq!(m.encode(), Err(EncodeError::ForbiddenByte));
        let m = Message::new("PRIVMSG", ["#c x", "hi"]);
        assert_eq!(m.encode(), Err(EncodeError::InvalidMiddleParam(0)));
        let m = Message::new("PRIVMSG", ["", "hi"]);
        assert_eq!(m.encode(), Err(EncodeError::InvalidMiddleParam(0)));
    }

    #[test]
    fn encode_with_tags_and_source() {
        let mut m = Message::new("PRIVMSG", ["#c", "x"]);
        m.tags.insert("+reply", Some("id 1".into()));
        m.source = Some(Source::new(&b"n!u@h"[..]));
        assert_eq!(
            m.encode().unwrap(),
            b"@+reply=id\\s1 :n!u@h PRIVMSG #c x\r\n".to_vec()
        );
    }
}
