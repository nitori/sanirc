//! The value of the `sts` capability (Strict Transport Security,
//! <https://ircv3.net/specs/extensions/sts>): comma-separated `key[=value]`
//! tokens. Which parts apply depends on the connection type, which is the
//! caller's business.

use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StsPolicy {
    /// Upgrade policy: the secure port to reconnect to. Only meaningful on a
    /// plaintext connection.
    pub port: Option<u16>,
    /// Persistence policy: how long to connect only securely. Only meaningful on
    /// a secure connection. Zero disables a stored policy.
    pub duration: Option<Duration>,
    /// The server agrees to be put on preload lists (secure connections only).
    pub preload: bool,
}

impl StsPolicy {
    /// Parse a capability value. Unknown tokens are ignored; a key whose value
    /// is malformed counts as missing. Keys may occur only once, so the first
    /// occurrence wins.
    pub fn parse(value: &str) -> Self {
        let mut policy = Self::default();
        let (mut seen_port, mut seen_duration) = (false, false);
        for token in value.split(',') {
            let (key, val) = match token.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (token, None),
            };
            match key {
                "port" if !seen_port => {
                    seen_port = true;
                    policy.port = val.and_then(parse_port);
                }
                "duration" if !seen_duration => {
                    seen_duration = true;
                    policy.duration = val
                        .filter(|v| is_digits(v))
                        .and_then(|v| v.parse().ok())
                        .map(Duration::from_secs);
                }
                "preload" => policy.preload = true,
                _ => {}
            }
        }
        policy
    }
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_port(s: &str) -> Option<u16> {
    is_digits(s)
        .then(|| s.parse().ok())
        .flatten()
        .filter(|&p| p != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: u64) -> Option<Duration> {
        Some(Duration::from_secs(s))
    }

    #[test]
    fn single_keys() {
        assert_eq!(StsPolicy::parse("port=6697").port, Some(6697));
        assert_eq!(
            StsPolicy::parse("duration=2592000").duration,
            secs(2_592_000)
        );
        assert_eq!(StsPolicy::parse("duration=0").duration, secs(0));
        assert!(StsPolicy::parse("duration=1,preload").preload);
    }

    #[test]
    fn combined_and_unknown_tokens() {
        let p = StsPolicy::parse("unknown,duration=31536000,foo=bar,port=7000");
        assert_eq!(
            p,
            StsPolicy {
                port: Some(7000),
                duration: secs(31_536_000),
                preload: false,
            }
        );
        // A value on preload is ignored.
        assert!(StsPolicy::parse("preload=yes").preload);
    }

    #[test]
    fn malformed_values_count_as_missing() {
        for bad in [
            "port",
            "port=",
            "port=0",
            "port=70000",
            "port=+1",
            "port=66 97",
        ] {
            assert_eq!(StsPolicy::parse(bad).port, None, "{bad}");
        }
        for bad in [
            "duration",
            "duration=",
            "duration=-1",
            "duration=1.5",
            "duration=+5",
        ] {
            assert_eq!(StsPolicy::parse(bad).duration, None, "{bad}");
        }
        assert_eq!(StsPolicy::parse(""), StsPolicy::default());
    }

    #[test]
    fn first_occurrence_wins() {
        assert_eq!(StsPolicy::parse("port=6697,port=7000").port, Some(6697));
        assert_eq!(StsPolicy::parse("duration=x,duration=5").duration, None);
    }

    #[test]
    fn keys_are_case_sensitive() {
        assert_eq!(StsPolicy::parse("PORT=6697"), StsPolicy::default());
    }
}
