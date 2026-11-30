//! `labeled-response` (with `batch`): the lines a command sends back to its
//! sender carry the client's `label`. No line: `ACK`. One line: the tag on
//! it. More: a `labeled-response` batch around them, the label on its start.
//!
//! The lines are found after the command ran, among the output queued for
//! the sender, and tagged there (other recipients keep their shared bytes).
//! A command that answers through a job (password hashing, …) and sent
//! nothing yet hands its label to that job, so the job's answer carries it.

use std::sync::Arc;

use sanirc_proto::{Command, Message};

use crate::caps::{LABELED_RESPONSE, RENDER_CAPS};
use crate::core::Core;
use crate::reply::Event;
use crate::server::{JobId, Output, SessionId};

/// Longer labels are ignored (the spec's limit).
const MAX_LABEL: usize = 64;

/// A label to answer, and where.
#[derive(Clone, Debug)]
pub struct Label {
    pub session: SessionId,
    pub value: String,
}

impl Core {
    /// The label of `msg`, if its session asked for labeled responses.
    pub fn label_of(&self, session: SessionId, msg: &Message) -> Option<Label> {
        let s = self.sessions.get(&session)?;
        if !s.caps.has(LABELED_RESPONSE) {
            return None;
        }
        let value = msg.tags.get("label")?;
        (!value.is_empty() && value.len() <= MAX_LABEL).then(|| Label {
            session,
            value: value.to_string(),
        })
    }

    /// Label what was queued for `label.session` since `start`. Nothing
    /// queued, but a job started (its id at least `first_job`): the job
    /// answers instead. Nothing at all: `ACK`.
    pub fn finish_label(&mut self, label: Label, start: usize, first_job: u64) {
        let Some(session) = self.sessions.get(&label.session) else {
            return;
        };
        let render_caps = session.caps.intersect(RENDER_CAPS);
        let mine: Vec<usize> = (start..self.out.len())
            .filter(|&i| matches!(&self.out[i], Output::Send { to, .. } if *to == label.session))
            .collect();
        let label_tag = tag("label", &label.value);
        match mine.as_slice() {
            [] => {
                let job = self
                    .jobs
                    .keys()
                    .filter(|j| j.0 >= first_job)
                    .min_by_key(|j| j.0)
                    .copied();
                match job {
                    Some(job) => {
                        self.job_labels.insert(job, label);
                    }
                    None => {
                        let ack = self.server_line(render_caps, "ACK", vec![]);
                        let line = with_tag(&ack, &label_tag);
                        self.out.push_back(Output::Send {
                            to: label.session,
                            line,
                        });
                    }
                }
            }
            [only] => retag(&mut self.out[*only], &label_tag),
            [first, .., last] => {
                let (first, last) = (*first, *last);
                let reference = format!("{:x}", self.next_batch);
                self.next_batch += 1;
                let batch_tag = tag("batch", &reference);
                for &i in &mine {
                    retag(&mut self.out[i], &batch_tag);
                }
                let open = self.server_line(
                    render_caps,
                    "BATCH",
                    vec![format!("+{reference}"), "labeled-response".into()],
                );
                let close = self.server_line(render_caps, "BATCH", vec![format!("-{reference}")]);
                self.out.insert(
                    last + 1,
                    Output::Send {
                        to: label.session,
                        line: close,
                    },
                );
                self.out.insert(
                    first,
                    Output::Send {
                        to: label.session,
                        line: with_tag(&open, &label_tag),
                    },
                );
            }
        }
    }

    /// The label a job answers, if its command handed it on.
    pub fn take_job_label(&mut self, job: JobId) -> Option<Label> {
        self.job_labels.remove(&job)
    }

    pub fn next_job_id(&self) -> u64 {
        self.next_job
    }

    /// A line from the server, rendered for `caps` (e.g. its time).
    fn server_line(&self, caps: crate::caps::CapSet, verb: &str, params: Vec<String>) -> Arc<[u8]> {
        Event {
            source: Some(self.config.name.clone()),
            command: Command::verb(verb),
            params,
            time_ms: self.now.unix_ms,
            msgid: None,
            account: None,
            alt: None,
            client_tags: Default::default(),
        }
        .render(caps)
    }
}

/// `key=value`, the value escaped.
fn tag(key: &str, value: &str) -> Vec<u8> {
    let mut out = key.as_bytes().to_vec();
    out.push(b'=');
    sanirc_proto::tags::escape_value_into(value.as_bytes(), &mut out);
    out
}

fn retag(output: &mut Output, tag: &[u8]) {
    if let Output::Send { line, .. } = output {
        *line = with_tag(line, tag);
    }
}

/// `line` with one more tag in front.
fn with_tag(line: &[u8], tag: &[u8]) -> Arc<[u8]> {
    let mut out = Vec::with_capacity(line.len() + tag.len() + 2);
    out.push(b'@');
    out.extend_from_slice(tag);
    match line.strip_prefix(b"@") {
        Some(rest) => {
            out.push(b';');
            out.extend_from_slice(rest);
        }
        None => {
            out.push(b' ');
            out.extend_from_slice(line);
        }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_go_in_front() {
        assert_eq!(
            &*with_tag(b":s PONG s x\r\n", b"label=a"),
            b"@label=a :s PONG s x\r\n"
        );
        assert_eq!(
            &*with_tag(b"@time=t :s PONG s x\r\n", b"label=a"),
            b"@label=a;time=t :s PONG s x\r\n"
        );
        assert_eq!(tag("label", "a b;c"), b"label=a\\sb\\:c");
    }
}
