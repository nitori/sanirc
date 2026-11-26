//! Message source (prefix): `nick!user@host` or a server name.

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    raw: Vec<u8>,
}

impl Source {
    pub fn new(raw: impl Into<Vec<u8>>) -> Self {
        Self { raw: raw.into() }
    }

    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// The nick, or the whole source for a server name.
    pub fn nick(&self) -> &[u8] {
        let end = self
            .raw
            .iter()
            .position(|&b| b == b'!' || b == b'@')
            .unwrap_or(self.raw.len());
        &self.raw[..end]
    }

    pub fn user(&self) -> Option<&[u8]> {
        let bang = self.raw.iter().position(|&b| b == b'!')?;
        let rest = &self.raw[bang + 1..];
        let end = rest.iter().position(|&b| b == b'@').unwrap_or(rest.len());
        Some(&rest[..end])
    }

    pub fn host(&self) -> Option<&[u8]> {
        let at = self.raw.iter().position(|&b| b == b'@')?;
        Some(&self.raw[at + 1..])
    }

    /// Heuristic: a source without user/host that contains a dot is a server.
    pub fn is_server(&self) -> bool {
        !self.raw.iter().any(|&b| b == b'!' || b == b'@') && self.raw.contains(&b'.')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_hostmask() {
        let s = Source::new(&b"nick!user@host.example"[..]);
        assert_eq!(s.nick(), b"nick");
        assert_eq!(s.user(), Some(&b"user"[..]));
        assert_eq!(s.host(), Some(&b"host.example"[..]));
        assert!(!s.is_server());
    }

    #[test]
    fn partial_forms() {
        let s = Source::new(&b"nick@host"[..]);
        assert_eq!(s.nick(), b"nick");
        assert_eq!(s.user(), None);
        assert_eq!(s.host(), Some(&b"host"[..]));

        let s = Source::new(&b"irc.example.net"[..]);
        assert_eq!(s.nick(), b"irc.example.net");
        assert!(s.is_server());
    }
}
