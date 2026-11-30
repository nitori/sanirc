use std::borrow::Cow;

use encoding_rs::Encoding;

/// Per-connection decoding policy: UTF-8 first, then a legacy fallback.
///
/// Decoding is per parameter, so one line can mix a UTF-8 nick with a Latin-1
/// message. When the server advertises `UTF8ONLY`, the fallback is skipped and
/// invalid input is decoded lossily as a safety net.
#[derive(Clone, Copy, Debug)]
pub struct Decoder {
    fallback: &'static Encoding,
    utf8_only: bool,
}

impl Decoder {
    pub fn new(fallback: &'static Encoding) -> Self {
        Self {
            fallback,
            utf8_only: false,
        }
    }

    pub fn set_utf8_only(&mut self, utf8_only: bool) {
        self.utf8_only = utf8_only;
    }

    pub fn decode<'a>(&self, bytes: &'a [u8]) -> Cow<'a, str> {
        match std::str::from_utf8(bytes) {
            Ok(s) => Cow::Borrowed(s),
            Err(_) if self.utf8_only => String::from_utf8_lossy(bytes),
            Err(_) => self.fallback.decode_without_bom_handling(bytes).0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_and_fallback() {
        let mut d = Decoder::new(encoding_rs::WINDOWS_1252);
        assert_eq!(d.decode("caf\u{e9}".as_bytes()), "caf\u{e9}");
        assert_eq!(d.decode(b"caf\xe9"), "caf\u{e9}");
        d.set_utf8_only(true);
        assert_eq!(d.decode(b"caf\xe9"), "caf\u{fffd}");
    }
}
