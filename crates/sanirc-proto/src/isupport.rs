//! ISUPPORT (005) tokens.

use std::collections::BTreeMap;

use crate::casemap::Casemapping;

/// Channel status prefixes, highest rank first, e.g. `(ov)@+`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefix {
    modes: Vec<u8>,
    symbols: Vec<u8>,
}

impl Default for Prefix {
    fn default() -> Self {
        Self {
            modes: b"ov".to_vec(),
            symbols: b"@+".to_vec(),
        }
    }
}

impl Prefix {
    /// Parse a PREFIX value. An empty value means no prefixes.
    pub fn parse(value: &str) -> Option<Self> {
        if value.is_empty() {
            return Some(Self {
                modes: Vec::new(),
                symbols: Vec::new(),
            });
        }
        let rest = value.strip_prefix('(')?;
        let (modes, symbols) = rest.split_once(')')?;
        if modes.len() != symbols.len() {
            return None;
        }
        Some(Self {
            modes: modes.as_bytes().to_vec(),
            symbols: symbols.as_bytes().to_vec(),
        })
    }

    pub fn modes(&self) -> &[u8] {
        &self.modes
    }

    pub fn symbols(&self) -> &[u8] {
        &self.symbols
    }

    pub fn is_prefix_mode(&self, mode: u8) -> bool {
        self.modes.contains(&mode)
    }

    pub fn mode_for_symbol(&self, symbol: u8) -> Option<u8> {
        let i = self.symbols.iter().position(|&s| s == symbol)?;
        Some(self.modes[i])
    }

    pub fn symbol_for_mode(&self, mode: u8) -> Option<u8> {
        let i = self.modes.iter().position(|&m| m == mode)?;
        Some(self.symbols[i])
    }

    /// 0 is the highest rank.
    pub fn rank(&self, mode: u8) -> Option<usize> {
        self.modes.iter().position(|&m| m == mode)
    }

    /// Strip leading status symbols (several with multi-prefix) from a NAMES entry.
    /// Returns the mode letters and the remainder.
    pub fn strip<'a>(&self, entry: &'a [u8]) -> (Vec<u8>, &'a [u8]) {
        let n = entry
            .iter()
            .take_while(|b| self.symbols.contains(b))
            .count();
        let modes = entry[..n]
            .iter()
            .filter_map(|&s| self.mode_for_symbol(s))
            .collect();
        (modes, &entry[n..])
    }

    /// Insert a mode letter into a rank-ordered set of letters.
    pub fn insert_sorted(&self, set: &mut Vec<u8>, mode: u8) {
        if set.contains(&mode) {
            return;
        }
        set.push(mode);
        set.sort_by_key(|m| self.rank(*m).unwrap_or(usize::MAX));
    }
}

/// How a channel mode uses parameters (CHANMODES types A–D).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeKind {
    /// List mode (ban, exempt, …): always takes a parameter.
    List,
    /// Always takes a parameter (key).
    AlwaysArg,
    /// Takes a parameter only when set (limit).
    SetArg,
    /// Never takes a parameter.
    NoArg,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChanModes {
    pub list: Vec<u8>,
    pub always_arg: Vec<u8>,
    pub set_arg: Vec<u8>,
    pub no_arg: Vec<u8>,
}

impl Default for ChanModes {
    fn default() -> Self {
        Self {
            list: b"beI".to_vec(),
            always_arg: b"k".to_vec(),
            set_arg: b"l".to_vec(),
            no_arg: b"imnpst".to_vec(),
        }
    }
}

impl ChanModes {
    pub fn parse(value: &str) -> Self {
        let mut groups = value.split(',').map(|g| g.as_bytes().to_vec());
        Self {
            list: groups.next().unwrap_or_default(),
            always_arg: groups.next().unwrap_or_default(),
            set_arg: groups.next().unwrap_or_default(),
            no_arg: groups.next().unwrap_or_default(),
        }
    }

    pub fn kind(&self, mode: u8) -> Option<ModeKind> {
        if self.list.contains(&mode) {
            Some(ModeKind::List)
        } else if self.always_arg.contains(&mode) {
            Some(ModeKind::AlwaysArg)
        } else if self.set_arg.contains(&mode) {
            Some(ModeKind::SetArg)
        } else if self.no_arg.contains(&mode) {
            Some(ModeKind::NoArg)
        } else {
            None
        }
    }
}

/// Accumulated ISUPPORT state with typed accessors for the tokens we act on.
#[derive(Clone, Debug, Default)]
pub struct ISupport {
    tokens: BTreeMap<String, Option<String>>,
    casemapping: Casemapping,
    prefix: Prefix,
    chanmodes: ChanModes,
}

impl ISupport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply the parameters of a 005 reply: `<client> <token>… :are supported`.
    pub fn apply_params(&mut self, params: &[Vec<u8>]) {
        if params.len() < 2 {
            return;
        }
        for raw in &params[1..params.len() - 1] {
            self.apply_token(&String::from_utf8_lossy(raw));
        }
    }

    pub fn apply_token(&mut self, token: &str) {
        if token.is_empty() {
            return;
        }
        if let Some(key) = token.strip_prefix('-') {
            self.tokens.remove(key);
        } else {
            let (key, value) = match token.split_once('=') {
                Some((k, v)) => (k, Some(unescape(v))),
                None => (token, None),
            };
            self.tokens.insert(key.to_string(), value);
        }
        self.refresh_cache();
    }

    fn refresh_cache(&mut self) {
        self.casemapping = self
            .value("CASEMAPPING")
            .and_then(Casemapping::from_token)
            .unwrap_or_default();
        self.prefix = match self.tokens.get("PREFIX") {
            Some(v) => Prefix::parse(v.as_deref().unwrap_or("")).unwrap_or_default(),
            None => Prefix::default(),
        };
        self.chanmodes = self
            .value("CHANMODES")
            .map(ChanModes::parse)
            .unwrap_or_default();
    }

    /// Raw lookup: `None` if absent, `Some(None)` if present without value.
    pub fn get(&self, key: &str) -> Option<Option<&str>> {
        self.tokens.get(key).map(Option::as_deref)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.tokens.contains_key(key)
    }

    fn value(&self, key: &str) -> Option<&str> {
        self.tokens.get(key)?.as_deref()
    }

    fn number(&self, key: &str) -> Option<usize> {
        self.value(key)?.parse().ok()
    }

    pub fn casemapping(&self) -> Casemapping {
        self.casemapping
    }

    pub fn prefix(&self) -> &Prefix {
        &self.prefix
    }

    pub fn chanmodes(&self) -> &ChanModes {
        &self.chanmodes
    }

    pub fn chantypes(&self) -> &[u8] {
        match self.tokens.get("CHANTYPES") {
            Some(v) => v.as_deref().unwrap_or("").as_bytes(),
            None => b"#&",
        }
    }

    pub fn is_channel(&self, name: &[u8]) -> bool {
        name.first().is_some_and(|b| self.chantypes().contains(b))
    }

    pub fn network(&self) -> Option<&str> {
        self.value("NETWORK")
    }

    /// Max parameterised mode changes per MODE line. `None` means unlimited.
    pub fn modes_per_line(&self) -> Option<usize> {
        match self.tokens.get("MODES") {
            None => Some(3),
            Some(None) => None,
            Some(Some(v)) => v.parse().ok().or(Some(3)),
        }
    }

    pub fn nicklen(&self) -> Option<usize> {
        self.number("NICKLEN")
    }

    pub fn channellen(&self) -> Option<usize> {
        self.number("CHANNELLEN")
    }

    pub fn topiclen(&self) -> Option<usize> {
        self.number("TOPICLEN")
    }

    pub fn linelen(&self) -> Option<usize> {
        self.number("LINELEN")
    }

    pub fn statusmsg(&self) -> &[u8] {
        self.value("STATUSMSG").unwrap_or("").as_bytes()
    }

    pub fn has_monitor(&self) -> bool {
        self.contains("MONITOR")
    }

    pub fn monitor_limit(&self) -> Option<usize> {
        self.number("MONITOR")
    }

    pub fn utf8only(&self) -> bool {
        self.contains("UTF8ONLY")
    }

    pub fn whox(&self) -> bool {
        self.contains("WHOX")
    }
}

/// ISUPPORT values escape bytes as `\xHH`.
fn unescape(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b.get(i + 1) == Some(&b'x') {
            let hex = std::str::from_utf8(&b[i + 2..i + 4]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isupport(tokens: &[&str]) -> ISupport {
        let mut s = ISupport::new();
        for t in tokens {
            s.apply_token(t);
        }
        s
    }

    #[test]
    fn defaults() {
        let s = ISupport::new();
        assert_eq!(s.casemapping(), Casemapping::Rfc1459);
        assert_eq!(s.chantypes(), b"#&");
        assert_eq!(s.prefix().symbols(), b"@+");
        assert_eq!(s.modes_per_line(), Some(3));
    }

    #[test]
    fn typed_tokens() {
        let s = isupport(&[
            "CASEMAPPING=ascii",
            "CHANTYPES=#",
            "PREFIX=(qaohv)~&@%+",
            "CHANMODES=beIq,k,flj,CFLMPQScgimnprstuz",
            "NETWORK=Example\\x20Net",
            "MODES",
            "NICKLEN=16",
            "UTF8ONLY",
            "MONITOR=100",
        ]);
        assert_eq!(s.casemapping(), Casemapping::Ascii);
        assert!(s.is_channel(b"#x"));
        assert!(!s.is_channel(b"&x"));
        assert_eq!(s.prefix().rank(b'q'), Some(0));
        assert_eq!(s.prefix().mode_for_symbol(b'%'), Some(b'h'));
        assert_eq!(s.chanmodes().kind(b'q'), Some(ModeKind::List));
        assert_eq!(s.chanmodes().kind(b'j'), Some(ModeKind::SetArg));
        assert_eq!(s.network(), Some("Example Net"));
        assert_eq!(s.modes_per_line(), None);
        assert_eq!(s.nicklen(), Some(16));
        assert!(s.utf8only());
        assert_eq!(s.monitor_limit(), Some(100));
    }

    #[test]
    fn negation() {
        let s = isupport(&["CASEMAPPING=ascii", "-CASEMAPPING"]);
        assert_eq!(s.casemapping(), Casemapping::Rfc1459);
    }

    #[test]
    fn apply_params_skips_client_and_trailing() {
        let mut s = ISupport::new();
        s.apply_params(&[
            b"me".to_vec(),
            b"NICKLEN=9".to_vec(),
            b"are supported by this server".to_vec(),
        ]);
        assert_eq!(s.nicklen(), Some(9));
        assert!(!s.contains("are supported by this server"));
    }

    #[test]
    fn prefix_strip_multi() {
        let p = Prefix::parse("(qaohv)~&@%+").unwrap();
        let (modes, rest) = p.strip(b"@+nick!u@h");
        assert_eq!(modes, b"ov".to_vec());
        assert_eq!(rest, b"nick!u@h");
        let mut set = vec![b'v'];
        p.insert_sorted(&mut set, b'o');
        assert_eq!(set, b"ov".to_vec());
    }

    #[test]
    fn empty_prefix() {
        let s = isupport(&["PREFIX="]);
        assert!(s.prefix().symbols().is_empty());
    }
}
