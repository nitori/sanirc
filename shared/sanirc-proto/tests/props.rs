use proptest::prelude::*;
use sanirc_proto::split::split_text;
use sanirc_proto::{LineBuffer, Message, Source};

fn middle_param() -> impl Strategy<Value = Vec<u8>> {
    // Non-empty, no space/CR/LF/NUL, not starting with ':'.
    proptest::collection::vec(
        any::<u8>().prop_filter("forbidden", |b| !b" \r\n\0".contains(b)),
        1..12,
    )
    .prop_filter("leading colon", |p| p[0] != b':')
}

fn trailing_param() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(
        any::<u8>().prop_filter("forbidden", |b| !b"\r\n\0".contains(b)),
        0..40,
    )
}

fn message() -> impl Strategy<Value = Message> {
    (
        "[A-Z]{1,10}",
        proptest::collection::vec(middle_param(), 0..5),
        proptest::option::of(trailing_param()),
        proptest::option::of("[a-z]{1,8}![a-z]{1,8}@[a-z.]{1,12}"),
        proptest::collection::vec(
            ("[a-z+][a-z0-9/.-]{0,10}", proptest::option::of(".{0,10}")),
            0..3,
        ),
    )
        .prop_map(|(cmd, mut params, trailing, source, tags)| {
            if let Some(t) = trailing {
                params.push(t);
            }
            let mut m = Message::new(&cmd, params);
            m.source = source.map(|s| Source::new(s.into_bytes()));
            for (k, v) in tags {
                m.tags.insert(k, v.filter(|v| !v.contains('\0')));
            }
            m
        })
}

proptest! {
    #[test]
    fn parse_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..600)) {
        let _ = Message::parse(&bytes);
    }

    #[test]
    fn framing_never_panics(chunks in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..64), 0..16)) {
        let mut buf = LineBuffer::with_max_len(32);
        for c in &chunks {
            buf.push(c);
            while let Some(line) = buf.next_line() {
                prop_assert!(!line.is_empty());
                prop_assert!(!line.iter().any(|b| b"\r\n\0".contains(b)));
                prop_assert!(line.len() <= 32);
            }
        }
    }

    #[test]
    fn encode_parse_round_trip(m in message()) {
        let encoded = m.encode().expect("generated messages are valid");
        let parsed = Message::parse(&encoded).expect("encoded messages parse");
        prop_assert_eq!(parsed, m);
    }

    #[test]
    fn split_preserves_content(text in "[ a-z\u{e9}\u{1F600}]{0,80}", max in 1usize..20) {
        let bytes = text.as_bytes();
        let chunks = split_text(bytes, max);
        for c in &chunks {
            prop_assert!(c.len() <= max.max(1) || c.len() <= 4);
        }
        // Content is preserved except for spaces consumed at break points.
        let joined: Vec<u8> = chunks.concat();
        let strip = |b: &[u8]| b.iter().copied().filter(|&c| c != b' ').collect::<Vec<u8>>();
        prop_assert_eq!(strip(&joined), strip(bytes));
    }
}
