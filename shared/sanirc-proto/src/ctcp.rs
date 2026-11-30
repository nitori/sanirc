//! CTCP framing: `\x01COMMAND params\x01` inside PRIVMSG/NOTICE text.

pub const DELIM: u8 = 0x01;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ctcp<'a> {
    pub command: &'a [u8],
    pub params: &'a [u8],
}

impl Ctcp<'_> {
    pub fn is(&self, command: &str) -> bool {
        self.command.eq_ignore_ascii_case(command.as_bytes())
    }
}

/// Parse CTCP text. The closing delimiter is optional.
pub fn parse(text: &[u8]) -> Option<Ctcp<'_>> {
    let inner = text.strip_prefix(&[DELIM])?;
    let inner = inner.strip_suffix(&[DELIM]).unwrap_or(inner);
    let (command, params) = match inner.iter().position(|&b| b == b' ') {
        Some(p) => (&inner[..p], &inner[p + 1..]),
        None => (inner, &inner[inner.len()..]),
    };
    if command.is_empty() {
        return None;
    }
    Some(Ctcp { command, params })
}

pub fn encode(command: &str, params: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(command.len() + params.len() + 3);
    out.push(DELIM);
    out.extend_from_slice(command.as_bytes());
    if !params.is_empty() {
        out.push(b' ');
        out.extend_from_slice(params);
    }
    out.push(DELIM);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action() {
        let c = parse(b"\x01ACTION waves\x01").unwrap();
        assert!(c.is("action"));
        assert_eq!(c.params, b"waves");
    }

    #[test]
    fn unterminated_and_bare() {
        let c = parse(b"\x01VERSION").unwrap();
        assert!(c.is("VERSION"));
        assert!(c.params.is_empty());
        assert!(parse(b"\x01\x01").is_none());
        assert!(parse(b"hello").is_none());
    }

    #[test]
    fn round_trip() {
        assert_eq!(encode("ACTION", b"waves"), b"\x01ACTION waves\x01".to_vec());
        assert_eq!(encode("VERSION", b""), b"\x01VERSION\x01".to_vec());
    }
}
