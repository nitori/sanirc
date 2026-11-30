//! Nick/channel case folding. Operates on bytes and only folds ASCII-range octets,
//! so it is independent of the payload encoding.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Casemapping {
    Ascii,
    /// `A-Z[]\~` fold to `a-z{}|^`. The default until ISUPPORT says otherwise.
    #[default]
    Rfc1459,
    /// Like rfc1459 but `~` and `^` are distinct.
    StrictRfc1459,
}

impl Casemapping {
    pub fn from_token(token: &str) -> Option<Self> {
        match token.to_ascii_lowercase().as_str() {
            "ascii" => Some(Casemapping::Ascii),
            "rfc1459" => Some(Casemapping::Rfc1459),
            "strict-rfc1459" => Some(Casemapping::StrictRfc1459),
            _ => None,
        }
    }

    pub fn fold_byte(self, b: u8) -> u8 {
        match (self, b) {
            (_, b'A'..=b'Z') => b + 32,
            (Casemapping::Rfc1459 | Casemapping::StrictRfc1459, b'[') => b'{',
            (Casemapping::Rfc1459 | Casemapping::StrictRfc1459, b']') => b'}',
            (Casemapping::Rfc1459 | Casemapping::StrictRfc1459, b'\\') => b'|',
            (Casemapping::Rfc1459, b'~') => b'^',
            _ => b,
        }
    }

    pub fn fold(self, s: &[u8]) -> Vec<u8> {
        s.iter().map(|&b| self.fold_byte(b)).collect()
    }

    pub fn eq(self, a: &[u8], b: &[u8]) -> bool {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(&x, &y)| self.fold_byte(x) == self.fold_byte(y))
    }

    pub fn key(self, s: &[u8]) -> IrcKey {
        IrcKey(self.fold(s))
    }
}

/// A case-folded name, suitable as a map key.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IrcKey(Vec<u8>);

impl IrcKey {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc1459() {
        let c = Casemapping::Rfc1459;
        assert!(c.eq(b"Nick[a]\\~", b"nick{a}|^"));
        assert_eq!(c.key(b"FOO"), c.key(b"foo"));
    }

    #[test]
    fn strict_and_ascii() {
        assert!(!Casemapping::StrictRfc1459.eq(b"a~", b"a^"));
        assert!(Casemapping::StrictRfc1459.eq(b"a[", b"A{"));
        assert!(!Casemapping::Ascii.eq(b"a[", b"a{"));
        assert!(Casemapping::Ascii.eq(b"ABC", b"abc"));
    }

    #[test]
    fn non_ascii_untouched() {
        assert!(!Casemapping::Rfc1459.eq("\u{c9}".as_bytes(), "\u{e9}".as_bytes()));
    }

    #[test]
    fn tokens() {
        assert_eq!(
            Casemapping::from_token("RFC1459"),
            Some(Casemapping::Rfc1459)
        );
        assert_eq!(Casemapping::from_token("rfc7613"), None);
    }
}
