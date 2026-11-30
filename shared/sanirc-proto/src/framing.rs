//! Splitting a byte stream into IRC lines.
//!
//! Line endings are normalised: `\r\n`, a bare `\n` and a bare `\r` all terminate
//! a line, and the empty lines this produces are skipped. NUL bytes are stripped.
//! A peer that never sends a terminator cannot make the buffer grow without bound:
//! anything beyond `max_len` is discarded up to the next terminator.

/// Generous default: 8191 bytes of tags plus a 512 byte message, rounded up.
pub const DEFAULT_MAX_LINE_LEN: usize = 16 * 1024;

#[derive(Debug)]
pub struct LineBuffer {
    buf: Vec<u8>,
    max_len: usize,
    /// Dropping bytes until the next terminator because a line got too long.
    discarding: bool,
    overflows: u64,
}

impl Default for LineBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl LineBuffer {
    pub fn new() -> Self {
        Self::with_max_len(DEFAULT_MAX_LINE_LEN)
    }

    pub fn with_max_len(max_len: usize) -> Self {
        Self {
            buf: Vec::new(),
            max_len: max_len.max(1),
            discarding: false,
            overflows: 0,
        }
    }

    /// Number of lines dropped because they exceeded the maximum length.
    pub fn overflows(&self) -> u64 {
        self.overflows
    }

    /// Append received bytes.
    pub fn push(&mut self, mut data: &[u8]) {
        if self.discarding {
            match data.iter().position(|&b| is_terminator(b)) {
                Some(pos) => {
                    self.discarding = false;
                    data = &data[pos..];
                }
                None => return,
            }
        }
        self.buf.extend_from_slice(data);

        // Guard the trailing partial line.
        let partial_start = self
            .buf
            .iter()
            .rposition(|&b| is_terminator(b))
            .map_or(0, |p| p + 1);
        if self.buf.len() - partial_start > self.max_len {
            self.buf.truncate(partial_start);
            self.discarding = true;
            self.overflows += 1;
        }
    }

    /// Take the next complete, non-empty line (without terminator, NULs removed).
    pub fn next_line(&mut self) -> Option<Vec<u8>> {
        loop {
            let pos = self.buf.iter().position(|&b| is_terminator(b))?;
            let mut line: Vec<u8> = self.buf.drain(..=pos).take(pos).collect();
            if line.len() > self.max_len {
                self.overflows += 1;
                continue;
            }
            line.retain(|&b| b != 0);
            if !line.is_empty() {
                return Some(line);
            }
        }
    }
}

fn is_terminator(b: u8) -> bool {
    b == b'\r' || b == b'\n'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(buf: &mut LineBuffer) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| buf.next_line()).collect()
    }

    #[test]
    fn crlf_lf_and_cr() {
        let mut b = LineBuffer::new();
        b.push(b"one\r\ntwo\nthree\rfour");
        assert_eq!(
            lines(&mut b),
            vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]
        );
        b.push(b"\r\n");
        assert_eq!(lines(&mut b), vec![b"four".to_vec()]);
    }

    #[test]
    fn crlf_split_across_pushes() {
        let mut b = LineBuffer::new();
        b.push(b"PING :x\r");
        assert_eq!(lines(&mut b), vec![b"PING :x".to_vec()]);
        b.push(b"\nPING :y\r\n");
        assert_eq!(lines(&mut b), vec![b"PING :y".to_vec()]);
    }

    #[test]
    fn empty_lines_skipped_and_nul_stripped() {
        let mut b = LineBuffer::new();
        b.push(b"\r\n\r\n\na\0b\r\n\0\r\n");
        assert_eq!(lines(&mut b), vec![b"ab".to_vec()]);
    }

    #[test]
    fn overflowing_partial_line_is_discarded() {
        let mut b = LineBuffer::with_max_len(8);
        b.push(b"ok\r\n0123456789");
        b.push(b"more garbage");
        b.push(b"\r\nnext\r\n");
        assert_eq!(lines(&mut b), vec![b"ok".to_vec(), b"next".to_vec()]);
        assert_eq!(b.overflows(), 1);
    }

    #[test]
    fn overflowing_complete_line_is_discarded() {
        let mut b = LineBuffer::with_max_len(4);
        b.push(b"toolong\nok\n");
        assert_eq!(lines(&mut b), vec![b"ok".to_vec()]);
        assert_eq!(b.overflows(), 1);
    }
}
