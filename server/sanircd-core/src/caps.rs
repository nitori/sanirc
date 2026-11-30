//! The capability registry and CAP negotiation.
//!
//! Capabilities are declared once (built-in ones here, modules' at startup)
//! and negotiated generically: a new capability never touches this code.
//! Each session holds its enabled set as a bitset.

use crate::reply::MAX_LINE;
use crate::server::{Server, SessionId};
use sanirc_proto::numeric::*;

/// An index into the registry; also the bit in a [`CapSet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapId(u8);

/// The built-in capabilities, registered first and in this order.
pub const CAP_NOTIFY: CapId = CapId(0);
pub const ECHO_MESSAGE: CapId = CapId(1);
pub const MESSAGE_TAGS: CapId = CapId(2);
pub const MULTI_PREFIX: CapId = CapId(3);
pub const SERVER_TIME: CapId = CapId(4);
pub const ACCOUNT_NOTIFY: CapId = CapId(5);
pub const ACCOUNT_TAG: CapId = CapId(6);
pub const EXTENDED_JOIN: CapId = CapId(7);
pub const AWAY_NOTIFY: CapId = CapId(8);
pub const CHGHOST: CapId = CapId(9);
pub const INVITE_NOTIFY: CapId = CapId(10);
pub const SETNAME: CapId = CapId(11);
pub const USERHOST_IN_NAMES: CapId = CapId(12);
pub const BATCH: CapId = CapId(13);
pub const LABELED_RESPONSE: CapId = CapId(14);

/// Capabilities that change how a line is rendered (tags, or another set
/// of parameters). Recipients are grouped by these when one event goes to
/// many.
pub const RENDER_CAPS: CapSet = CapSet(
    (1 << MESSAGE_TAGS.0) | (1 << SERVER_TIME.0) | (1 << ACCOUNT_TAG.0) | (1 << EXTENDED_JOIN.0),
);

/// A set of capabilities. At most 64 can be registered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CapSet(u64);

impl CapSet {
    pub fn has(self, cap: CapId) -> bool {
        self.0 & (1 << cap.0) != 0
    }

    pub fn insert(&mut self, cap: CapId) {
        self.0 |= 1 << cap.0;
    }

    pub fn remove(&mut self, cap: CapId) {
        self.0 &= !(1 << cap.0);
    }

    pub fn intersect(self, other: CapSet) -> CapSet {
        CapSet(self.0 & other.0)
    }
}

/// A capability as a module declares it.
#[derive(Clone, Debug)]
pub struct CapSpec {
    /// e.g. `sasl` or `sanirc/threads`.
    pub name: String,
    /// The value shown in `CAP LS 302`, e.g. `PLAIN,EXTERNAL`.
    pub value: Option<String>,
    /// Capabilities that must be enabled with it.
    pub requires: Vec<String>,
}

impl CapSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: None,
            requires: Vec::new(),
        }
    }

    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn requires(mut self, cap: impl Into<String>) -> Self {
        self.requires.push(cap.into());
        self
    }
}

struct CapDef {
    name: String,
    value: Option<String>,
    requires: Vec<CapId>,
}

pub struct CapRegistry {
    defs: Vec<CapDef>,
}

impl CapRegistry {
    pub fn new() -> Self {
        let mut reg = Self { defs: Vec::new() };
        for (id, name) in [
            (CAP_NOTIFY, "cap-notify"),
            (ECHO_MESSAGE, "echo-message"),
            (MESSAGE_TAGS, "message-tags"),
            (MULTI_PREFIX, "multi-prefix"),
            (SERVER_TIME, "server-time"),
            (ACCOUNT_NOTIFY, "account-notify"),
            (ACCOUNT_TAG, "account-tag"),
            (EXTENDED_JOIN, "extended-join"),
            (AWAY_NOTIFY, "away-notify"),
            (CHGHOST, "chghost"),
            (INVITE_NOTIFY, "invite-notify"),
            (SETNAME, "setname"),
            (USERHOST_IN_NAMES, "userhost-in-names"),
            (BATCH, "batch"),
            (LABELED_RESPONSE, "labeled-response"),
        ] {
            let mut spec = CapSpec::new(name);
            if id == LABELED_RESPONSE {
                // Its responses come in batches.
                spec = spec.requires("batch");
            }
            let got = reg.register(spec).expect("built-in caps register");
            debug_assert_eq!(got, id);
        }
        reg
    }

    pub fn register(&mut self, spec: CapSpec) -> Result<CapId, String> {
        if self.find(&spec.name).is_some() {
            return Err(format!("capability {:?} declared twice", spec.name));
        }
        if self.defs.len() >= 64 {
            return Err("more than 64 capabilities".into());
        }
        let requires = spec
            .requires
            .iter()
            .map(|r| {
                self.find(r)
                    .ok_or_else(|| format!("{:?} requires unknown capability {r:?}", spec.name))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.defs.push(CapDef {
            name: spec.name,
            value: spec.value,
            requires,
        });
        Ok(CapId(self.defs.len() as u8 - 1))
    }

    pub fn find(&self, name: &str) -> Option<CapId> {
        self.defs
            .iter()
            .position(|d| d.name == name)
            .map(|i| CapId(i as u8))
    }

    /// `name` or `name=value` (with 302), sorted by name.
    fn listing(&self, set: Option<CapSet>, values: bool) -> Vec<String> {
        let mut out: Vec<String> = self
            .defs
            .iter()
            .enumerate()
            .filter(|(i, _)| set.is_none_or(|s| s.has(CapId(*i as u8))))
            .map(|(_, d)| match (&d.value, values) {
                (Some(v), true) => format!("{}={v}", d.name),
                _ => d.name.clone(),
            })
            .collect();
        out.sort();
        out
    }

    /// Apply a `CAP REQ` list to `current`: all or nothing.
    fn request(&self, current: CapSet, list: &str, v302: bool) -> Option<CapSet> {
        let mut new = current;
        for token in list.split(' ').filter(|t| !t.is_empty()) {
            let (off, name) = match token.strip_prefix('-') {
                Some(n) => (true, n),
                None => (false, token),
            };
            let cap = self.find(name)?;
            if off {
                // 302 clients have cap-notify for good.
                if cap == CAP_NOTIFY && v302 {
                    return None;
                }
                new.remove(cap);
            } else {
                new.insert(cap);
            }
        }
        let deps_ok = self
            .defs
            .iter()
            .enumerate()
            .all(|(i, d)| !new.has(CapId(i as u8)) || d.requires.iter().all(|r| new.has(*r)));
        deps_ok.then_some(new)
    }
}

/// `CAP LS`, `LIST`, `REQ`, `END`. LS and REQ hold registration until END.
pub fn cap(srv: &mut Server, id: SessionId, p: &[String]) {
    let sub = p[0].to_ascii_uppercase();
    let core = &mut srv.core;
    let registered = core.user_of(id).registered;
    let nick = core.user_of(id).nick().to_string();
    match sub.as_str() {
        "LS" => {
            let session = core.session_mut(id);
            if p.get(1)
                .and_then(|v| v.parse::<u32>().ok())
                .is_some_and(|v| v >= 302)
            {
                session.cap_version = 302;
                session.caps.insert(CAP_NOTIFY);
            }
            if !registered {
                session.cap_negotiating = true;
            }
            let values = session.cap_version >= 302;
            let items = core.caps.listing(None, values);
            send_list(srv, id, &nick, "LS", &items, values);
        }
        "LIST" => {
            let caps = core.session(id).caps;
            let values = core.session(id).cap_version >= 302;
            let items = core.caps.listing(Some(caps), false);
            send_list(srv, id, &nick, "LIST", &items, values);
        }
        "REQ" => {
            if !registered {
                core.session_mut(id).cap_negotiating = true;
            }
            let wanted = p.get(1).map_or("", String::as_str);
            let session = core.session(id);
            let v302 = session.cap_version >= 302;
            match core.caps.request(session.caps, wanted, v302) {
                Some(new) => {
                    core.session_mut(id).caps = new;
                    core.reply(id, None, "CAP", [nick.as_str(), "ACK", wanted]);
                }
                None => core.reply(id, None, "CAP", [nick.as_str(), "NAK", wanted]),
            }
        }
        "END" => {
            if core.session(id).cap_negotiating {
                core.session_mut(id).cap_negotiating = false;
                srv.notify_cap_end(id);
                crate::commands::try_register(srv, id);
            }
        }
        _ => core.numeric(id, ERR_INVALIDCAPCMD, [sub.as_str(), "Invalid CAP command"]),
    }
}

/// `CAP <nick> LS|LIST [*] :<items>`, split over several lines when long.
/// Only 302 clients understand the `*` continuation; others get one line.
fn send_list(srv: &mut Server, id: SessionId, nick: &str, sub: &str, items: &[String], v302: bool) {
    let core = &mut srv.core;
    let overhead = core.config.name.len() + nick.len() + sub.len() + 16;
    let lines = if v302 {
        crate::reply::pack(items, MAX_LINE - overhead)
    } else {
        vec![items.join(" ")]
    };
    if lines.is_empty() {
        core.reply(id, None, "CAP", [nick, sub, ""]);
        return;
    }
    let last = lines.len() - 1;
    for (i, line) in lines.iter().enumerate() {
        if i < last {
            core.reply(id, None, "CAP", [nick, sub, "*", line]);
        } else {
            core.reply(id, None, "CAP", [nick, sub, line]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_all_or_nothing() {
        let mut reg = CapRegistry::new();
        let sasl = reg.register(CapSpec::new("sasl").value("PLAIN")).unwrap();
        let dep = reg
            .register(CapSpec::new("x/dep").requires("message-tags"))
            .unwrap();
        let set = reg
            .request(CapSet::default(), "sasl server-time", false)
            .unwrap();
        assert!(set.has(sasl) && set.has(SERVER_TIME));
        assert!(reg.request(set, "sasl nope", false).is_none());
        assert!(reg.request(set, "x/dep", false).is_none());
        let set = reg.request(set, "x/dep message-tags -sasl", false).unwrap();
        assert!(set.has(dep) && !set.has(sasl));
        assert!(reg.request(set, "-cap-notify", true).is_none());
        assert!(reg.request(set, "-cap-notify", false).is_some());
        assert!(reg.register(CapSpec::new("sasl")).is_err());
        assert!(reg.register(CapSpec::new("y").requires("missing")).is_err());
        assert_eq!(
            reg.listing(None, true),
            [
                "account-notify",
                "account-tag",
                "away-notify",
                "batch",
                "cap-notify",
                "chghost",
                "echo-message",
                "extended-join",
                "invite-notify",
                "labeled-response",
                "message-tags",
                "multi-prefix",
                "sasl=PLAIN",
                "server-time",
                "setname",
                "userhost-in-names",
                "x/dep"
            ]
        );
    }
}
