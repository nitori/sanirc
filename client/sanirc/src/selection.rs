//! Text selection in the scrollback: the model plus the pure helpers (word
//! boundaries, per-line ranges, clipboard text). Hit testing and painting live
//! in the workspace.
//!
//! Positions are `(line id, byte offset)` into a line's *displayed* text, i.e.
//! with formatting codes removed. Line ids are stable across scrollback trimming
//! (see `Buffer::first_id`).

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPos {
    pub line: u64,
    pub offset: usize,
}

impl TextPos {
    pub fn new(line: u64, offset: usize) -> Self {
        Self { line, offset }
    }
}

/// What a drag extends by: set by the click count that started it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Granularity {
    Char,
    Word,
    Line,
}

#[derive(Clone, Debug)]
pub struct TextSelection {
    pub granularity: Granularity,
    /// The unit under the initial click; always stays selected while dragging.
    anchor: (TextPos, TextPos),
    pub start: TextPos,
    pub end: TextPos,
}

/// How a selection covers one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineSpan {
    /// Selected bytes of the displayed text.
    pub text: Range<usize>,
    /// The time and prefix columns are selected (and get copied) too.
    pub whole: bool,
}

impl TextSelection {
    /// Start a selection on the unit `[from, to]` (equal for a plain click).
    pub fn new(granularity: Granularity, from: TextPos, to: TextPos) -> Self {
        Self {
            granularity,
            anchor: (from, to),
            start: from,
            end: to,
        }
    }

    /// Extend to the unit `[from, to]` under the pointer.
    pub fn extend(&mut self, from: TextPos, to: TextPos) {
        if from < self.anchor.0 {
            self.start = from;
            self.end = self.anchor.1;
        } else {
            self.start = self.anchor.0;
            self.end = to.max(self.anchor.1);
        }
    }

    /// Shift+click: keep the end farther from the click as the new anchor.
    pub fn extend_from_far_end(&mut self, from: TextPos, to: TextPos) {
        if from < self.start {
            self.anchor = (self.end, self.end);
        } else {
            self.anchor = (self.start, self.start);
        }
        self.extend(from, to);
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// First and last line touched. A selection ending at offset 0 of a later
    /// line does not include that line.
    pub fn lines(&self) -> Option<(u64, u64)> {
        if self.is_empty() {
            return None;
        }
        let last = if self.end.offset == 0 && self.end.line > self.start.line {
            self.end.line - 1
        } else {
            self.end.line
        };
        Some((self.start.line, last))
    }

    /// The part of line `line` (displayed text of `len` bytes) that is selected.
    pub fn span(&self, line: u64, len: usize) -> Option<LineSpan> {
        let (first, last) = self.lines()?;
        if line < first || line > last {
            return None;
        }
        let from = if line == self.start.line {
            self.start.offset.min(len)
        } else {
            0
        };
        let to = if line == self.end.line {
            self.end.offset.min(len)
        } else {
            len
        };
        Some(LineSpan {
            text: from..to.max(from),
            whole: first != last && from == 0,
        })
    }
}

/// The selection unit around `offset` for a double click: the whitespace-
/// delimited token, minus punctuation that usually isn't part of a nick or
/// URL (`nick:`, `(https://…)`); or the run of whitespace.
pub fn word_at(text: &str, offset: usize) -> Range<usize> {
    let offset = floor_char_boundary(text, offset.min(text.len()));
    let at = text[offset..]
        .chars()
        .next()
        .or_else(|| text[..offset].chars().next_back());
    let Some(at) = at else {
        return offset..offset;
    };
    let space = at.is_whitespace();
    let same = |c: char| c.is_whitespace() == space;
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| same(c))
        .last()
        .map_or(offset, |(i, _)| i);
    let end = text[offset..]
        .char_indices()
        .find(|&(_, c)| !same(c))
        .map_or(text.len(), |(i, _)| offset + i);
    if space {
        return start..end;
    }
    const TRIM: &[char] = &['"', '\'', '(', ')', '<', '>', ',', '.', ';', ':', '!', '?'];
    let token = &text[start..end];
    let trimmed = token.trim_matches(TRIM);
    if trimmed.is_empty() {
        return start..end;
    }
    // Clicking on trimmed punctuation still selects the core word.
    let lead = token.len() - token.trim_start_matches(TRIM).len();
    start + lead..start + lead + trimmed.len()
}

fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// One line as copied: the displayed text plus, for whole lines, the columns.
pub struct CopyLine<'a> {
    pub time: &'a str,
    /// Prefix as shown (nick, `*`, `-nick-`, …).
    pub prefix: &'a str,
    /// Chat messages are copied as `<nick> text`.
    pub is_message: bool,
    pub text: &'a str,
    pub span: LineSpan,
}

/// Clipboard text for the selected parts of some lines.
pub fn copy_text(lines: &[CopyLine<'_>], newline: &str) -> String {
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str(newline);
        }
        if l.span.whole {
            out.push_str(l.time);
            out.push(' ');
            if l.is_message {
                out.push('<');
                out.push_str(l.prefix);
                out.push('>');
            } else {
                out.push_str(l.prefix);
            }
            out.push(' ');
        }
        out.push_str(&l.text[l.span.text.clone()]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: u64, offset: usize) -> TextPos {
        TextPos::new(line, offset)
    }

    #[test]
    fn spans_single_and_multi_line() {
        let mut s = TextSelection::new(Granularity::Char, p(5, 3), p(5, 3));
        assert!(s.span(5, 10).is_none());
        s.extend(p(5, 7), p(5, 7));
        assert_eq!(
            s.span(5, 10),
            Some(LineSpan {
                text: 3..7,
                whole: false
            })
        );
        // Dragging upwards keeps the anchor as the end.
        s.extend(p(3, 2), p(3, 2));
        assert_eq!((s.start, s.end), (p(3, 2), p(5, 3)));
        assert_eq!(s.span(3, 10).unwrap().text, 2..10);
        assert!(!s.span(3, 10).unwrap().whole);
        assert_eq!(
            s.span(4, 8),
            Some(LineSpan {
                text: 0..8,
                whole: true
            })
        );
        assert_eq!(s.span(5, 10).unwrap().text, 0..3);
        assert!(s.span(6, 10).is_none());
    }

    #[test]
    fn end_at_line_start_excludes_that_line() {
        let mut s = TextSelection::new(Granularity::Char, p(1, 4), p(1, 4));
        s.extend(p(2, 0), p(2, 0));
        assert_eq!(s.lines(), Some((1, 1)));
        assert_eq!(s.span(1, 9).unwrap().text, 4..9);
        assert!(s.span(2, 9).is_none());
    }

    #[test]
    fn word_granularity_keeps_anchor_word() {
        let mut s = TextSelection::new(Granularity::Word, p(1, 4), p(1, 9));
        s.extend(p(1, 0), p(1, 2));
        assert_eq!((s.start, s.end), (p(1, 0), p(1, 9)));
        s.extend(p(2, 3), p(2, 6));
        assert_eq!((s.start, s.end), (p(1, 4), p(2, 6)));
    }

    #[test]
    fn shift_click_extends_from_far_end() {
        let mut s = TextSelection::new(Granularity::Char, p(2, 2), p(2, 2));
        s.extend(p(4, 1), p(4, 1));
        s.extend_from_far_end(p(1, 0), p(1, 0));
        assert_eq!((s.start, s.end), (p(1, 0), p(4, 1)));
        s.extend_from_far_end(p(3, 5), p(3, 5));
        assert_eq!((s.start, s.end), (p(1, 0), p(3, 5)));
    }

    #[test]
    fn words() {
        let t = "nick: see (https://x.org/a?b=c), ok…";
        assert_eq!(&t[word_at(t, 1)], "nick");
        assert_eq!(&t[word_at(t, 4)], "nick");
        assert_eq!(&t[word_at(t, 15)], "https://x.org/a?b=c");
        assert_eq!(&t[word_at(t, 5)], " ");
        assert_eq!(&t[word_at(t, t.len())], "ok…");
        assert_eq!(word_at("[away]", 2), 0..6);
        assert_eq!(word_at("...", 1), 0..3);
        assert_eq!(word_at("", 0), 0..0);
        // Inside a multi-byte char.
        assert_eq!(&t[word_at(t, t.len() - 1)], "ok…");
    }

    #[test]
    fn copy_formats_whole_lines() {
        let lines = [
            CopyLine {
                time: "12:00",
                prefix: "alice",
                is_message: true,
                text: "hello there",
                span: LineSpan {
                    text: 6..11,
                    whole: false,
                },
            },
            CopyLine {
                time: "12:01",
                prefix: "bob",
                is_message: true,
                text: "hi",
                span: LineSpan {
                    text: 0..2,
                    whole: true,
                },
            },
            CopyLine {
                time: "12:02",
                prefix: "-->",
                is_message: false,
                text: "carol joined",
                span: LineSpan {
                    text: 0..5,
                    whole: true,
                },
            },
        ];
        assert_eq!(
            copy_text(&lines, "\n"),
            "there\n12:01 <bob> hi\n12:02 --> carol"
        );
    }
}
