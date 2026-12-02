//! Rich text for displayed lines.
//!
//! A line's left column and body are each a [`RichText`]: a sequence of
//! [`Inline`] elements. Plain styled text is [`Inline::Text`]; everything
//! *special* (nicks, channels, links, later emotes) is an entity holding the
//! styled runs it covers, so formatting inside a link survives.
//!
//! Incoming text is parsed once ([`RichText::from_irc`]) and then enriched by
//! passes ([`passes`]) that turn ranges of plain text into entities. The
//! flattened text is cached, so selection, copying and hit testing work on
//! byte offsets without re-parsing.
//!
//! No UI types here: colours are palette indexes or RGB values, as in the
//! formatting parser.

pub mod events;
pub mod links;
pub mod passes;
pub mod runs;
pub mod template;

use std::ops::Range;

pub use events::{EventKind, LineKind, Templates, TextEvent};
use sanirc_proto::formatting;
pub use sanirc_proto::formatting::{Color, Style};

/// A piece of text in one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub style: Style,
}

impl Run {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: Style::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    Text(Run),
    /// A nick: the sender in the left column, the actor of an event, or a
    /// mention in a message.
    Nick {
        nick: String,
        content: Vec<Run>,
    },
    Channel {
        name: String,
        content: Vec<Run>,
    },
    /// A URL, opened with the system handler.
    Link {
        target: String,
        content: Vec<Run>,
    },
}

impl Inline {
    pub fn runs(&self) -> &[Run] {
        match self {
            Inline::Text(run) => std::slice::from_ref(run),
            Inline::Nick { content, .. }
            | Inline::Channel { content, .. }
            | Inline::Link { content, .. } => content,
        }
    }

    /// Anything but plain text.
    pub fn is_entity(&self) -> bool {
        !matches!(self, Inline::Text(_))
    }

    fn len(&self) -> usize {
        self.runs().iter().map(|r| r.text.len()).sum()
    }
}

/// Inline elements plus their flattened text, built once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichText {
    inlines: Vec<Inline>,
    text: String,
    /// Byte offset of each inline in `text`.
    starts: Vec<usize>,
}

impl RichText {
    pub fn new(inlines: Vec<Inline>) -> Self {
        let mut text = String::new();
        let mut starts = Vec::with_capacity(inlines.len());
        for inline in &inlines {
            starts.push(text.len());
            for run in inline.runs() {
                text.push_str(&run.text);
            }
        }
        Self {
            inlines,
            text,
            starts,
        }
    }

    pub fn plain(text: impl Into<String>) -> Self {
        let text = text.into();
        if text.is_empty() {
            return Self::default();
        }
        Self::new(vec![Inline::Text(Run::plain(text))])
    }

    /// Parse IRC formatting codes into styled text runs.
    pub fn from_irc(input: &str) -> Self {
        let (plain, spans) = formatting::parse(input);
        Self::new(
            spans
                .into_iter()
                .filter(|s| !s.range.is_empty())
                .map(|s| {
                    Inline::Text(Run {
                        text: plain[s.range].to_string(),
                        style: s.style,
                    })
                })
                .collect(),
        )
    }

    pub fn builder() -> Builder {
        Builder::default()
    }

    /// The displayed text, without formatting.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn inlines(&self) -> &[Inline] {
        &self.inlines
    }

    pub fn into_inlines(self) -> Vec<Inline> {
        self.inlines
    }

    /// Every styled run with its byte range and the inline it belongs to.
    pub fn runs(&self) -> impl Iterator<Item = (Range<usize>, &Style, &Inline)> {
        self.inlines
            .iter()
            .zip(&self.starts)
            .flat_map(|(inline, &start)| {
                let mut pos = start;
                inline.runs().iter().map(move |run| {
                    let range = pos..pos + run.text.len();
                    pos = range.end;
                    (range, &run.style, inline)
                })
            })
    }

    /// Entities (non-text inlines) with their byte ranges.
    pub fn entities(&self) -> impl Iterator<Item = (Range<usize>, &Inline)> {
        self.inlines
            .iter()
            .zip(&self.starts)
            .filter(|(i, _)| i.is_entity())
            .map(|(i, &start)| (start..start + i.len(), i))
    }

    /// The entity covering byte `offset`, if any.
    pub fn entity_at(&self, offset: usize) -> Option<(Range<usize>, &Inline)> {
        self.entities()
            .find(|(r, _)| r.start <= offset && offset < r.end)
    }

    /// The first nick entity, e.g. the sender in a left column.
    pub fn first_nick(&self) -> Option<&str> {
        self.inlines.iter().find_map(|i| match i {
            Inline::Nick { nick, .. } => Some(nick.as_str()),
            _ => None,
        })
    }
}

/// Builds a [`RichText`] piece by piece.
#[derive(Default)]
pub struct Builder {
    inlines: Vec<Inline>,
}

impl Builder {
    /// Unformatted text.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.inlines.push(Inline::Text(Run::plain(text)));
        }
        self
    }

    /// Text with IRC formatting codes.
    pub fn irc(self, input: &str) -> Self {
        self.append(RichText::from_irc(input))
    }

    /// A nick entity showing `display` (the nick itself, or e.g. `<nick>`).
    pub fn nick(mut self, nick: impl Into<String>, display: impl Into<String>) -> Self {
        self.inlines.push(Inline::Nick {
            nick: nick.into(),
            content: vec![Run::plain(display)],
        });
        self
    }

    pub fn append(mut self, other: RichText) -> Self {
        self.inlines.extend(other.into_inlines());
        self
    }

    pub fn build(self) -> RichText {
        RichText::new(self.inlines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_irc_keeps_styles() {
        let t = RichText::from_irc("a\x02b\x02c");
        assert_eq!(t.text(), "abc");
        let runs: Vec<_> = t.runs().map(|(r, s, _)| (r, s.bold)).collect();
        assert_eq!(runs, vec![(0..1, false), (1..2, true), (2..3, false)]);
        assert!(RichText::from_irc("").is_empty());
    }

    #[test]
    fn builder_and_entities() {
        let t = RichText::builder()
            .nick("carol", "carol")
            .text(" waves at ")
            .irc("\x02you\x02")
            .build();
        assert_eq!(t.text(), "carol waves at you");
        assert_eq!(t.first_nick(), Some("carol"));
        let (range, inline) = t.entity_at(2).unwrap();
        assert_eq!(range, 0..5);
        assert!(matches!(inline, Inline::Nick { nick, .. } if nick == "carol"));
        assert!(t.entity_at(5).is_none());
        assert_eq!(t.entities().count(), 1);
    }
}
