//! Our own messages waiting for their `echo-message` echo.
//!
//! Each line we send (with `echo-message` enabled) gets an id, shown to the
//! application as [`MessageEvent::pending`](crate::MessageEvent::pending).
//! The echo is matched by its `label` (with `labeled-response`, directly or
//! through the labeled batch it is in), else by target, kind and text, oldest
//! first. Time only runs from when the line actually left the send queue.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use sanirc_proto::{IrcKey, Message};

/// Without an echo this long after sending, the message is late (shown dimmed).
pub const ECHO_LATE: Duration = Duration::from_secs(3);
/// After this long, no answer is expected any more.
pub const ECHO_GIVE_UP: Duration = Duration::from_secs(60);
/// Given-up entries are kept (a very late echo still matches) up to this many.
const KEEP_ABANDONED: usize = 100;

/// What a sent line was, for matching an echo without a label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoKind {
    Privmsg,
    Notice,
    Action,
}

#[derive(Debug)]
struct Pending {
    id: u64,
    target: IrcKey,
    kind: EchoKind,
    text: Vec<u8>,
    /// When the line left the send queue.
    sent_at: Option<Instant>,
    late: bool,
    abandoned: bool,
}

/// What a timeout found.
#[derive(Debug, PartialEq, Eq)]
pub enum Expired {
    Late(u64),
    Abandoned(u64),
}

#[derive(Debug, Default)]
pub struct Echoes {
    next_id: u64,
    /// Oldest first.
    pending: VecDeque<Pending>,
    /// Open labeled batches: reference → label.
    batches: HashMap<String, String>,
}

impl Echoes {
    /// Track a line about to be queued; its id (also its label: see
    /// [`label`]).
    pub fn add(&mut self, target: IrcKey, kind: EchoKind, text: Vec<u8>) -> u64 {
        self.next_id += 1;
        self.pending.push_back(Pending {
            id: self.next_id,
            target,
            kind,
            text,
            sent_at: None,
            late: false,
            abandoned: false,
        });
        self.next_id
    }

    /// The line of `id` was written to the transport.
    pub fn sent(&mut self, id: u64, now: Instant) {
        if let Some(p) = self.pending.iter_mut().find(|p| p.id == id) {
            p.sent_at = Some(now);
        }
    }

    /// The id a label of ours stands for.
    fn id_of(&self, label: &str) -> Option<u64> {
        let id = label.strip_prefix("sanirc-")?.parse().ok()?;
        self.pending.iter().any(|p| p.id == id).then_some(id)
    }

    /// Keep track of labeled batches; call for every `BATCH` line.
    pub fn batch(&mut self, msg: &Message) {
        let Some(reference) = msg
            .param(0)
            .map(|r| String::from_utf8_lossy(r).into_owned())
        else {
            return;
        };
        if let Some(open) = reference.strip_prefix('+') {
            if let Some(label) = msg.tags.get("label") {
                self.batches.insert(open.to_string(), label.to_string());
            }
        } else if let Some(closed) = reference.strip_prefix('-') {
            self.batches.remove(closed);
        }
    }

    /// The label of the labeled batch `msg` is in, if any.
    pub fn batch_label(&self, msg: &Message) -> Option<String> {
        self.batches.get(msg.tags.get("batch")?).cloned()
    }

    /// The label of the batch a `BATCH -ref` line closes.
    pub fn closing_label(&self, msg: &Message) -> Option<String> {
        let reference = msg.param(0)?.strip_prefix(b"-")?;
        self.batches
            .get(String::from_utf8_lossy(reference).as_ref())
            .cloned()
    }

    /// The pending id a received line answers, by its label or its batch's.
    pub fn answering(&self, msg: &Message) -> Option<u64> {
        let label = match msg.tags.get("label") {
            Some(label) => label,
            None => self.batches.get(msg.tags.get("batch")?)?,
        };
        self.id_of(label)
    }

    /// An echo of ours: the pending id it confirms, removed. `answering`:
    /// the id its label names, if any.
    pub fn echoed(
        &mut self,
        answering: Option<u64>,
        target: &IrcKey,
        kind: EchoKind,
        text: &[u8],
    ) -> Option<u64> {
        let at = match answering {
            Some(id) => self.pending.iter().position(|p| p.id == id)?,
            None => self
                .pending
                .iter()
                .position(|p| &p.target == target && p.kind == kind && p.text == text)?,
        };
        self.pending.remove(at).map(|p| p.id)
    }

    /// Refused: drop `id` (if still waiting) and say whether it was.
    pub fn failed(&mut self, id: u64) -> bool {
        match self.pending.iter().position(|p| p.id == id) {
            Some(at) => self.pending.remove(at).is_some(),
            None => false,
        }
    }

    /// The oldest message still waiting for `target` (for an unlabeled
    /// error naming it), removed.
    pub fn failed_for(&mut self, target: &IrcKey) -> Option<u64> {
        let at = self
            .pending
            .iter()
            .position(|p| &p.target == target && !p.abandoned)?;
        self.pending.remove(at).map(|p| p.id)
    }

    /// When [`expire`](Self::expire) has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        self.pending
            .iter()
            .filter(|p| !p.abandoned)
            .filter_map(|p| {
                let sent = p.sent_at?;
                Some(if p.late {
                    sent + ECHO_GIVE_UP
                } else {
                    sent + ECHO_LATE
                })
            })
            .min()
    }

    pub fn expire(&mut self, now: Instant) -> Vec<Expired> {
        let mut out = Vec::new();
        for p in self.pending.iter_mut().filter(|p| !p.abandoned) {
            let Some(sent) = p.sent_at else { continue };
            if !p.late && now >= sent + ECHO_LATE {
                p.late = true;
                out.push(Expired::Late(p.id));
            }
            if now >= sent + ECHO_GIVE_UP {
                p.abandoned = true;
                out.push(Expired::Abandoned(p.id));
            }
        }
        let abandoned = self.pending.iter().filter(|p| p.abandoned).count();
        for _ in KEEP_ABANDONED..abandoned {
            if let Some(at) = self.pending.iter().position(|p| p.abandoned) {
                self.pending.remove(at);
            }
        }
        out
    }

    /// The connection is gone: everything still waiting, which won't be
    /// answered now.
    pub fn close(&mut self) -> Vec<u64> {
        self.batches.clear();
        self.pending
            .drain(..)
            .filter(|p| !p.abandoned)
            .map(|p| p.id)
            .collect()
    }
}

/// The `label` tag value for pending `id`.
pub fn label(id: u64) -> String {
    format!("sanirc-{id}")
}

/// The `label` tag value for request `id` ([`ClientCommand::Request`](crate::ClientCommand::Request)).
pub fn request_label(id: u64) -> String {
    format!("sanirc-r{id}")
}

/// The request id a `label` tag names, if it's one of ours.
pub fn request_id(label: &str) -> Option<u64> {
    label.strip_prefix("sanirc-r")?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sanirc_proto::Casemapping;

    fn key(s: &str) -> IrcKey {
        Casemapping::Rfc1459.key(s.as_bytes())
    }

    #[test]
    fn late_then_given_up_counting_from_sending() {
        let t0 = Instant::now();
        let mut e = Echoes::default();
        let id = e.add(key("#c"), EchoKind::Privmsg, b"hi".to_vec());
        // Still in the send queue: no clock yet.
        assert_eq!(e.deadline(), None);
        e.sent(id, t0 + Duration::from_secs(10));
        assert_eq!(e.deadline(), Some(t0 + Duration::from_secs(13)));
        assert!(e.expire(t0 + Duration::from_secs(12)).is_empty());
        assert_eq!(e.expire(t0 + Duration::from_secs(13)), [Expired::Late(id)]);
        assert_eq!(e.deadline(), Some(t0 + Duration::from_secs(70)));
        assert_eq!(
            e.expire(t0 + Duration::from_secs(70)),
            [Expired::Abandoned(id)]
        );
        assert_eq!(e.deadline(), None);
        // A very late echo still matches.
        assert_eq!(
            e.echoed(None, &key("#C"), EchoKind::Privmsg, b"hi"),
            Some(id)
        );
    }

    #[test]
    fn matching_by_text_takes_the_oldest() {
        let mut e = Echoes::default();
        let a = e.add(key("#c"), EchoKind::Privmsg, b"same".to_vec());
        let b = e.add(key("#c"), EchoKind::Privmsg, b"same".to_vec());
        assert_eq!(e.echoed(None, &key("#c"), EchoKind::Action, b"same"), None);
        assert_eq!(
            e.echoed(None, &key("#c"), EchoKind::Privmsg, b"same"),
            Some(a)
        );
        assert_eq!(
            e.echoed(None, &key("#c"), EchoKind::Privmsg, b"same"),
            Some(b)
        );
        assert_eq!(e.echoed(None, &key("#c"), EchoKind::Privmsg, b"same"), None);
    }
}
