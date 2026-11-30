//! IRCv3 message tags. Keys and values are UTF-8 by specification; invalid UTF-8
//! is decoded lossily rather than rejected.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub key: String,
    /// `None` for a tag without a value. An empty value is normalised to `None`.
    pub value: Option<String>,
}

impl Tag {
    /// Client-only tags start with `+`.
    pub fn is_client_tag(&self) -> bool {
        self.key.starts_with('+')
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags(Vec<Tag>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidTagKey(pub String);

impl fmt::Display for InvalidTagKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid tag key {:?}", self.0)
    }
}

impl Tags {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Tag> {
        self.0.iter()
    }

    /// Value of a tag. A tag present without a value yields `Some("")`.
    /// If a key occurs more than once, the last occurrence wins.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|t| t.key == key)
            .map(|t| t.value.as_deref().unwrap_or(""))
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.iter().any(|t| t.key == key)
    }

    /// Set a tag, replacing any existing ones with the same key.
    pub fn insert(&mut self, key: impl Into<String>, value: Option<String>) {
        let key = key.into();
        self.0.retain(|t| t.key != key);
        self.0.push(Tag {
            key,
            value: value.filter(|v| !v.is_empty()),
        });
    }

    pub fn remove(&mut self, key: &str) {
        self.0.retain(|t| t.key != key);
    }

    /// Parse the tag section (without the leading `@`).
    pub fn parse(raw: &[u8]) -> Self {
        let tags = raw
            .split(|&b| b == b';')
            .filter(|t| !t.is_empty())
            .filter_map(|t| {
                let (key, value) = match t.iter().position(|&b| b == b'=') {
                    Some(p) => (&t[..p], Some(&t[p + 1..])),
                    None => (t, None),
                };
                if key.is_empty() {
                    return None;
                }
                let value = value
                    .map(unescape_value)
                    .map(|v| String::from_utf8_lossy(&v).into_owned())
                    .filter(|v| !v.is_empty());
                Some(Tag {
                    key: String::from_utf8_lossy(key).into_owned(),
                    value,
                })
            })
            .collect();
        Self(tags)
    }

    /// Serialise (without the leading `@`).
    pub fn encode(&self) -> Result<Vec<u8>, InvalidTagKey> {
        let mut out = Vec::new();
        for (i, tag) in self.0.iter().enumerate() {
            if !valid_key(&tag.key) {
                return Err(InvalidTagKey(tag.key.clone()));
            }
            if i > 0 {
                out.push(b';');
            }
            out.extend_from_slice(tag.key.as_bytes());
            if let Some(v) = &tag.value {
                out.push(b'=');
                escape_value_into(v.as_bytes(), &mut out);
            }
        }
        Ok(out)
    }
}

impl FromIterator<Tag> for Tags {
    fn from_iter<I: IntoIterator<Item = Tag>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// Whether `key` can be encoded: not empty, and no space, `;`, `=`, CR, LF
/// or NUL. (A parsed key can still hold a NUL, so a server relaying tags
/// checks them with this.)
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| !matches!(b, b' ' | b';' | b'=' | b'\r' | b'\n' | b'\0'))
}

pub fn unescape_value(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut it = raw.iter();
    while let Some(&b) = it.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match it.next() {
            Some(b':') => out.push(b';'),
            Some(b's') => out.push(b' '),
            Some(b'\\') => out.push(b'\\'),
            Some(b'r') => out.push(b'\r'),
            Some(b'n') => out.push(b'\n'),
            Some(&other) => out.push(other),
            None => {} // a trailing lone backslash is dropped
        }
    }
    out
}

pub fn escape_value_into(raw: &[u8], out: &mut Vec<u8>) {
    for &b in raw {
        match b {
            b';' => out.extend_from_slice(b"\\:"),
            b' ' => out.extend_from_slice(b"\\s"),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\0' => {}
            _ => out.push(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic() {
        let t = Tags::parse(b"time=2024-01-01T00:00:00.000Z;+typing=active;flag;empty=");
        assert_eq!(t.get("time"), Some("2024-01-01T00:00:00.000Z"));
        assert_eq!(t.get("+typing"), Some("active"));
        assert_eq!(t.get("flag"), Some(""));
        assert_eq!(t.get("empty"), Some(""));
        assert_eq!(t.get("missing"), None);
        assert!(t.iter().any(|t| t.is_client_tag()));
    }

    #[test]
    fn last_duplicate_wins() {
        let t = Tags::parse(b"a=1;a=2");
        assert_eq!(t.get("a"), Some("2"));
    }

    #[test]
    fn escapes_round_trip() {
        let raw = "semi; space \\ cr\r lf\n";
        let mut out = Vec::new();
        escape_value_into(raw.as_bytes(), &mut out);
        assert_eq!(out, b"semi\\:\\sspace\\s\\\\\\scr\\r\\slf\\n".to_vec());
        assert_eq!(unescape_value(&out), raw.as_bytes());
    }

    #[test]
    fn unescape_odd_sequences() {
        assert_eq!(unescape_value(b"a\\bc\\"), b"abc".to_vec());
    }

    #[test]
    fn encode_rejects_bad_key() {
        let mut t = Tags::new();
        t.insert("bad key", None);
        assert!(t.encode().is_err());
    }
}
