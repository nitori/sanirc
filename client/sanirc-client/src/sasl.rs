//! SASL helpers: payload construction and `AUTHENTICATE` chunking.

use crate::config::SaslMechanism;

/// Maximum payload bytes per `AUTHENTICATE` line.
const CHUNK: usize = 400;

/// The `AUTHENTICATE` parameters answering the server's initial `+` challenge.
pub(crate) fn initial_response(mech: &SaslMechanism) -> Vec<String> {
    match mech {
        SaslMechanism::Plain { username, password } => {
            // authzid \0 authcid \0 passwd, with authzid = authcid for compatibility.
            let mut raw = Vec::new();
            raw.extend_from_slice(username.as_bytes());
            raw.push(0);
            raw.extend_from_slice(username.as_bytes());
            raw.push(0);
            raw.extend_from_slice(password.as_bytes());
            chunks(&base64(&raw))
        }
        SaslMechanism::External => vec!["+".into()],
    }
}

/// Split an encoded payload into `AUTHENTICATE` arguments. An empty payload, or one
/// whose last chunk is exactly full, is terminated with `+`.
pub(crate) fn chunks(encoded: &str) -> Vec<String> {
    let mut out: Vec<String> = encoded
        .as_bytes()
        .chunks(CHUNK)
        // base64 output is ASCII, so byte chunks are valid strings.
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect();
    if encoded.len().is_multiple_of(CHUNK) {
        out.push("+".into());
    }
    out
}

pub(crate) fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        // RFC 4648 test vectors.
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), want);
        }
    }

    #[test]
    fn plain_payload() {
        let mech = SaslMechanism::Plain {
            username: "alice".into(),
            password: "hunter2".into(),
        };
        // "alice\0alice\0hunter2"
        assert_eq!(
            initial_response(&mech),
            vec!["YWxpY2UAYWxpY2UAaHVudGVyMg=="]
        );
    }

    #[test]
    fn chunking() {
        assert_eq!(chunks(""), vec!["+"]);
        let exact = "A".repeat(400);
        assert_eq!(chunks(&exact), vec![exact.clone(), "+".into()]);
        let long = "A".repeat(401);
        let c = chunks(&long);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].len(), 400);
        assert_eq!(c[1], "A");
    }
}
