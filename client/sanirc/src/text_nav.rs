//! Cursor movement in text: word and line boundaries, for the text input's
//! Ctrl+arrow, Home/End and their Shift (select) variants. GPUI-free.
//!
//! Words follow Unicode word boundaries; whitespace is skipped, and a run of
//! punctuation counts as a word of its own (as in most editors on Windows).
//! Home/End go to the start/end of the *current line*, so a multi-line text
//! area gets the usual behaviour; in a single-line input that's the whole text.

use unicode_segmentation::UnicodeSegmentation;

/// Start of the word before `offset` (Ctrl+Left).
pub fn word_left(text: &str, offset: usize) -> usize {
    text.split_word_bound_indices()
        .rev()
        .find(|&(start, word)| start < offset && !word.trim().is_empty())
        .map_or(0, |(start, _)| start)
}

/// Start of the next word after `offset` (Ctrl+Right), or the end of the
/// text: the cursor skips the rest of the current word and the space after it.
pub fn word_right(text: &str, offset: usize) -> usize {
    text.split_word_bound_indices()
        .find(|&(start, word)| start > offset && !word.trim().is_empty())
        .map_or(text.len(), |(start, _)| start)
}

/// Start of the line `offset` is in (Home).
pub fn line_start(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())]
        .rfind('\n')
        .map_or(0, |i| i + 1)
}

/// End of the line `offset` is in, before its line break (End).
pub fn line_end(text: &str, offset: usize) -> usize {
    let offset = offset.min(text.len());
    text[offset..].find('\n').map_or(text.len(), |i| offset + i)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All stops of `step` from `from`, until it stops moving.
    fn walk(text: &str, from: usize, step: fn(&str, usize) -> usize) -> Vec<usize> {
        let mut stops = Vec::new();
        let mut at = from;
        loop {
            let next = step(text, at);
            if next == at {
                return stops;
            }
            stops.push(next);
            at = next;
        }
    }

    #[test]
    fn words_right() {
        let t = "hello  world, foo";
        // h0 w7 ,12 f14 end17
        assert_eq!(walk(t, 0, word_right), [7, 12, 14, 17]);
        assert_eq!(word_right(t, 2), 7, "from inside a word");
        assert_eq!(word_right("", 0), 0);
    }

    #[test]
    fn words_left() {
        let t = "hello  world, foo";
        assert_eq!(walk(t, t.len(), word_left), [14, 12, 7, 0]);
        assert_eq!(word_left(t, 9), 7, "from inside a word");
        assert_eq!(word_left(t, 7), 0, "from a word's start: the previous one");
        assert_eq!(word_left("   ", 3), 0);
    }

    #[test]
    fn words_with_unicode_and_irc_text() {
        let t = "grüße an @bob: ok";
        assert_eq!(word_right(t, 0), "grüße ".len());
        assert_eq!(word_left(t, t.len()), t.len() - 2);
        // Nicks with IRC's special characters.
        let t = "hi [bob]";
        assert_eq!(walk(t, 0, word_right), [3, 4, 7, 8]);
    }

    #[test]
    fn home_and_end_are_per_line() {
        let single = "just one line";
        assert_eq!(line_start(single, 5), 0);
        assert_eq!(line_end(single, 5), single.len());

        let multi = "first\nsecond line\nthird";
        let in_second = multi.find("line").unwrap();
        assert_eq!(line_start(multi, in_second), 6);
        assert_eq!(line_end(multi, in_second), 17);
        // At a line's end: that line, not the next.
        assert_eq!(line_start(multi, 17), 6);
        assert_eq!(line_end(multi, 17), 17);
        // At a line's start.
        assert_eq!(line_start(multi, 18), 18);
        assert_eq!(line_end(multi, 18), multi.len());
        assert_eq!(line_end(multi, 0), 5);
    }
}
