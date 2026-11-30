//! Enrichment passes: find ranges in the flattened text and turn them into
//! entities. Each pass leaves existing entities alone, so the order decides
//! precedence (e.g. links before nicks, so a nick inside a URL stays a URL).

use std::ops::Range;

use crate::links::{self, LinkKind};
use crate::{Inline, RichText, Run};

/// What a found range becomes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entity {
    Nick(String),
    Channel(String),
    Link(String),
}

impl Entity {
    fn into_inline(self, content: Vec<Run>) -> Inline {
        match self {
            Entity::Nick(nick) => Inline::Nick { nick, content },
            Entity::Channel(name) => Inline::Channel { name, content },
            Entity::Link(target) => Inline::Link { target, content },
        }
    }
}

/// URLs and channel names (`chantypes` are the network's channel prefixes).
pub fn links(text: RichText, chantypes: &[u8]) -> RichText {
    let found = links::detect(text.text(), chantypes)
        .into_iter()
        .map(|l| {
            let entity = match l.kind {
                LinkKind::Url => Entity::Link(l.target),
                LinkKind::Channel => Entity::Channel(l.target),
            };
            (l.range, entity)
        })
        .collect();
    wrap(text, found)
}

/// Words that `is_nick` accepts become nick entities, e.g. members of the
/// channel a message was sent to.
pub fn nicks(text: RichText, is_nick: impl Fn(&str) -> bool) -> RichText {
    let flat = text.text();
    let is_nick_char = |c: char| c.is_alphanumeric() || "[]\\`_^{|}-".contains(c);
    let mut found = Vec::new();
    let mut start = None;
    for (i, c) in flat
        .char_indices()
        .chain(std::iter::once((flat.len(), ' ')))
    {
        match (start, is_nick_char(c)) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                let word = &flat[s..i];
                if is_nick(word) {
                    found.push((s..i, Entity::Nick(word.to_string())));
                }
                start = None;
            }
            _ => {}
        }
    }
    wrap(text, found)
}

/// Turn ranges of the flattened text into entities. Ranges overlapping an
/// existing entity, or an earlier range, are ignored.
pub fn wrap(text: RichText, mut found: Vec<(Range<usize>, Entity)>) -> RichText {
    let existing: Vec<Range<usize>> = text.entities().map(|(r, _)| r).collect();
    found.retain(|(r, _)| {
        !r.is_empty() && !existing.iter().any(|e| e.start < r.end && r.start < e.end)
    });
    if found.is_empty() {
        return text;
    }
    found.sort_by_key(|(r, _)| r.start);
    let mut kept: Vec<(Range<usize>, Entity)> = Vec::with_capacity(found.len());
    for (r, e) in found {
        if kept.last().is_none_or(|(prev, _)| prev.end <= r.start) {
            kept.push((r, e));
        }
    }

    let mut out = Vec::new();
    let mut ranges = kept.into_iter().peekable();
    // The entity being collected: its range end, kind and runs so far.
    let mut open: Option<(usize, Entity, Vec<Run>)> = None;
    let mut pos = 0;
    for inline in text.into_inlines() {
        let run = match inline {
            Inline::Text(run) => run,
            other => {
                pos += other.runs().iter().map(|r| r.text.len()).sum::<usize>();
                out.push(other);
                continue;
            }
        };
        let run_start = pos;
        let run_end = pos + run.text.len();
        let piece = |a: usize, b: usize| Run {
            text: run.text[a - run_start..b - run_start].to_string(),
            style: run.style,
        };
        let mut at = run_start;
        while at < run_end {
            if let Some((end, _, content)) = &mut open {
                let to = (*end).min(run_end);
                content.push(piece(at, to));
                at = to;
                if at == *end {
                    let (_, entity, content) = open.take().unwrap();
                    out.push(entity.into_inline(content));
                }
            } else if let Some((r, _)) = ranges.peek()
                && r.start < run_end
            {
                if r.start > at {
                    out.push(Inline::Text(piece(at, r.start)));
                    at = r.start;
                }
                let (r, entity) = ranges.next().unwrap();
                open = Some((r.end, entity, Vec::new()));
            } else {
                out.push(Inline::Text(piece(at, run_end)));
                at = run_end;
            }
        }
        pos = run_end;
    }
    RichText::new(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_across_formatting_keeps_styles() {
        let t = links(
            RichText::from_irc("go https://exa\x02mple\x02.com now"),
            b"#",
        );
        assert_eq!(t.text(), "go https://example.com now");
        let (range, inline) = t.entity_at(5).unwrap();
        assert_eq!(&t.text()[range], "https://example.com");
        match inline {
            Inline::Link { target, content } => {
                assert_eq!(target, "https://example.com");
                let bold: Vec<_> = content
                    .iter()
                    .map(|r| (r.text.as_str(), r.style.bold))
                    .collect();
                assert_eq!(
                    bold,
                    vec![("https://exa", false), ("mple", true), (".com", false)]
                );
            }
            other => panic!("not a link: {other:?}"),
        }
        assert_eq!(t.entities().count(), 1);
    }

    #[test]
    fn channels_and_nicks() {
        let t = links(RichText::plain("alice: join #rust"), b"#");
        let t = nicks(t, |w| w.eq_ignore_ascii_case("alice") || w == "rust");
        let kinds: Vec<_> = t
            .entities()
            .map(|(r, i)| (t.text()[r].to_string(), i.clone()))
            .map(|(s, i)| match i {
                Inline::Nick { .. } => format!("nick {s}"),
                Inline::Channel { .. } => format!("channel {s}"),
                _ => format!("other {s}"),
            })
            .collect();
        // `rust` inside `#rust` is already a channel, so it isn't a nick.
        assert_eq!(kinds, vec!["nick alice", "channel #rust"]);
    }

    #[test]
    fn nick_inside_link_is_not_wrapped() {
        let t = links(RichText::plain("https://x.org/bob ok"), b"#");
        let t = nicks(t, |w| w == "bob");
        assert_eq!(t.entities().count(), 1);
        assert!(matches!(t.entity_at(0), Some((_, Inline::Link { .. }))));
    }

    #[test]
    fn existing_entities_are_kept() {
        let t = RichText::builder()
            .nick("carol", "carol")
            .text(" says hi to bob")
            .build();
        let t = nicks(t, |w| w == "bob" || w == "carol");
        let nicks: Vec<_> = t.entities().map(|(r, _)| &t.text()[r]).collect();
        assert_eq!(nicks, vec!["carol", "bob"]);
        assert_eq!(t.text(), "carol says hi to bob");
    }

    #[test]
    fn multibyte_ranges() {
        let t = links(
            RichText::from_irc("ä \x0304ö\x03 https://ü.example/ß ."),
            b"#",
        );
        assert_eq!(t.text(), "ä ö https://ü.example/ß .");
        let (range, _) = t.entities().next().unwrap();
        assert_eq!(&t.text()[range], "https://ü.example/ß");
    }
}
