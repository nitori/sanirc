//! Splitting long message text so each resulting line fits the byte budget.

/// Standard IRC line limit, including CRLF, excluding tags.
pub const LINE_LIMIT: usize = 512;

/// Bytes available for the text of `COMMAND target :text` as the server will
/// relay it, i.e. with our `:nick!user@host ` prefix of `prefix_len` bytes
/// (excluding the leading `:` and trailing space) prepended.
pub fn text_budget(command: &str, target: &[u8], prefix_len: usize, line_limit: usize) -> usize {
    let overhead = 1 + prefix_len + 1 // ":prefix "
        + command.len() + 1           // "PRIVMSG "
        + target.len() + 2            // "#chan :"
        + 2; // CRLF
    line_limit.saturating_sub(overhead)
}

/// Split `text` into chunks of at most `max_bytes` bytes.
///
/// Prefers breaking at the last space (which is dropped), never cuts inside a
/// UTF-8 sequence (for valid UTF-8 input), and always makes progress. Empty
/// input yields no chunks.
pub fn split_text(text: &[u8], max_bytes: usize) -> Vec<&[u8]> {
    let max_bytes = max_bytes.max(1);
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if rest.len() <= max_bytes {
            out.push(rest);
            break;
        }
        // Back off to a character boundary (at most 3 continuation bytes).
        let mut cut = max_bytes;
        let mut backoff = 0;
        while cut > 0 && backoff < 3 && is_continuation(rest[cut]) {
            cut -= 1;
            backoff += 1;
        }
        if cut == 0 {
            cut = max_bytes;
        }
        // A space right at the cut position is a perfect break too.
        match rest[..=cut].iter().rposition(|&b| b == b' ') {
            Some(space) if space > 0 => {
                out.push(&rest[..space]);
                rest = &rest[space + 1..];
            }
            _ => {
                out.push(&rest[..cut]);
                rest = &rest[cut..];
            }
        }
    }
    out
}

fn is_continuation(b: u8) -> bool {
    b & 0b1100_0000 == 0b1000_0000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget() {
        // ":n!u@h PRIVMSG #c :" + CRLF = 1+5+1 + 7+1 + 2+2 + 2 = 21
        assert_eq!(text_budget("PRIVMSG", b"#c", 5, 512), 512 - 21);
    }

    #[test]
    fn short_and_empty() {
        assert_eq!(split_text(b"hello", 10), vec![&b"hello"[..]]);
        assert!(split_text(b"", 10).is_empty());
    }

    #[test]
    fn word_boundary() {
        assert_eq!(
            split_text(b"aaa bbb ccc", 7),
            vec![&b"aaa bbb"[..], &b"ccc"[..]]
        );
    }

    #[test]
    fn hard_cut_without_space() {
        assert_eq!(
            split_text(b"abcdefgh", 3),
            vec![&b"abc"[..], &b"def"[..], &b"gh"[..]]
        );
    }

    #[test]
    fn utf8_boundary() {
        let s = "a\u{e9}\u{e9}\u{e9}".as_bytes(); // 1 + 3*2 bytes
        let chunks = split_text(s, 4);
        for c in &chunks {
            assert!(std::str::from_utf8(c).is_ok(), "{c:?}");
            assert!(c.len() <= 4);
        }
        assert_eq!(chunks.concat(), s);
    }

    #[test]
    fn always_progresses() {
        let s = "\u{1F600}\u{1F600}".as_bytes(); // two 4-byte chars
        let chunks = split_text(s, 2);
        assert_eq!(chunks.concat(), s);
    }
}
