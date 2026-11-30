//! File names from network, channel and nick names.

/// A file or directory name for `name` that is valid on every platform and
/// unique: characters that aren't allowed (or are special) are percent-encoded
/// rather than replaced, so two different names never share a file. Bytes that
/// aren't UTF-8 are percent-encoded too.
pub fn file_name(name: &[u8]) -> String {
    let mut out = String::with_capacity(name.len());
    let encode = |out: &mut String, bytes: &[u8]| {
        for b in bytes {
            out.push_str(&format!("%{b:02X}"));
        }
    };
    for chunk in name.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c.is_control()
                || matches!(
                    c,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '%'
                )
            {
                let mut buf = [0; 4];
                encode(&mut out, c.encode_utf8(&mut buf).as_bytes());
            } else {
                out.push(c);
            }
        }
        encode(&mut out, chunk.invalid());
    }
    if out.is_empty() {
        return "%00".into();
    }
    // Hidden files and `.`/`..`; Windows drops trailing dots and spaces.
    if out.starts_with('.') {
        out.replace_range(..1, "%2E");
    }
    if out.ends_with('.') || out.ends_with(' ') {
        let last = out.pop().expect("not empty");
        encode(&mut out, &[last as u8]);
    }
    // Windows reserved device names, also with an extension (`con.log`).
    let stem = out
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        let first = out.remove(0);
        out.insert_str(0, &format!("%{:02X}", first as u8));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_names_stay() {
        assert_eq!(file_name(b"#sanirc"), "#sanirc");
        assert_eq!(file_name(b"Libera.Chat"), "Libera.Chat");
        assert_eq!(file_name("#café".as_bytes()), "#café");
        assert_eq!(file_name(b"[bob]"), "[bob]");
    }

    #[test]
    fn special_characters_are_encoded_uniquely() {
        assert_eq!(file_name(b"#a/b"), "#a%2Fb");
        assert_eq!(file_name(b"#a%2Fb"), "#a%252Fb");
        assert_ne!(file_name(b"#a/b"), file_name(b"#a_b"));
        assert_eq!(file_name(b"a|b?"), "a%7Cb%3F");
        assert_eq!(file_name(b"#\xe9t\xe9"), "#%E9t%E9");
        assert_eq!(file_name(b""), "%00");
    }

    #[test]
    fn platform_traps() {
        assert_eq!(file_name(b".."), "%2E%2E");
        assert_eq!(file_name(b".hidden"), "%2Ehidden");
        assert_eq!(file_name(b"name."), "name%2E");
        assert_eq!(file_name(b"con"), "%63on");
        assert_eq!(file_name(b"COM1"), "%43OM1");
        assert_eq!(file_name(b"nul.log"), "%6Eul.log");
        assert_eq!(file_name(b"console"), "console");
    }
}
