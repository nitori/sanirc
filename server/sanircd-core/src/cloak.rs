//! Host cloaks: what others see instead of a user's address or host name
//! (user mode `+x`). Each cloak is made of keyed hashes (HMAC-SHA256 with the
//! server's secret key), so the same address always gives the same cloak and
//! bans keep working, while nobody without the key can work out the address
//! (a plain hash of the 2³² IPv4 addresses could simply be looked up).
//!
//! - An IPv4 address gives three segments, for the /32, /24 and /16:
//!   `k3x9q2ab.mf7ttq2z.a2b3c4d5.ip`, so `*.mf7ttq2z.a2b3c4d5.ip` bans the /24.
//! - IPv6 the same with colons, for the /64, /48 and /32 (privacy addresses
//!   change within a /64): `k3x9q2ab:mf7ttq2z:a2b3c4d5:ip`.
//! - A host name keeps its domain: `foo.bar.example.net` gives
//!   `k3x9q2ab.example.net` (one hash over the whole name), with
//!   `example.co.uk`-style domains kept whole.
//!
//! Logging in to an account doesn't change a user's host.

use std::net::IpAddr;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// The shortest key accepted.
pub const MIN_KEY_LEN: usize = 30;

/// Two-label public suffixes: a host name under one of these keeps three
/// labels (`example.co.uk`), others keep two (`example.net`). Our own list,
/// so cloaks don't change with a dependency update. Adding to it changes the
/// cloaks of hosts under the new suffix (and bans on them).
const SECOND_LEVEL: &[&str] = &[
    "ac.jp", "ac.uk", "ac.za", "co.id", "co.il", "co.in", "co.jp", "co.ke", "co.kr", "co.nz",
    "co.th", "co.uk", "co.za", "com.ar", "com.au", "com.br", "com.cn", "com.co", "com.eg",
    "com.hk", "com.mx", "com.my", "com.ng", "com.pe", "com.ph", "com.pk", "com.pl", "com.sa",
    "com.sg", "com.tr", "com.tw", "com.ua", "com.vn", "edu.au", "gov.uk", "ltd.uk", "me.uk",
    "ne.jp", "net.au", "net.br", "net.cn", "net.nz", "net.uk", "or.jp", "org.au", "org.br",
    "org.nz", "org.uk", "org.za", "plc.uk",
];

/// Makes cloaks with one key.
#[derive(Clone)]
pub struct Cloaker {
    key: Vec<u8>,
    ip_suffix: String,
}

impl std::fmt::Debug for Cloaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cloaker")
            .field("ip_suffix", &self.ip_suffix)
            .finish_non_exhaustive()
    }
}

impl Cloaker {
    /// `ip_suffix` ends address cloaks (`ip`).
    pub fn new(key: &str, ip_suffix: &str) -> Self {
        Self {
            key: key.as_bytes().to_vec(),
            ip_suffix: ip_suffix.to_string(),
        }
    }

    /// 8 base32 characters (40 bits) of HMAC-SHA256 over `kind` and `input`.
    fn segment(&self, kind: &str, input: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("HMAC takes any key length");
        mac.update(kind.as_bytes());
        mac.update(b"\0");
        mac.update(input.as_bytes());
        base32(&mac.finalize().into_bytes()[..5])
    }

    /// The cloak of an address.
    pub fn ip(&self, ip: IpAddr) -> String {
        let suffix = &self.ip_suffix;
        match ip.to_canonical() {
            IpAddr::V4(v4) => {
                let [a, b, c, _] = v4.octets();
                let s32 = self.segment("v4/32", &v4.to_string());
                let s24 = self.segment("v4/24", &format!("{a}.{b}.{c}"));
                let s16 = self.segment("v4/16", &format!("{a}.{b}"));
                format!("{s32}.{s24}.{s16}.{suffix}")
            }
            IpAddr::V6(v6) => {
                let groups = v6.segments();
                let prefix = |n: usize| {
                    groups[..n]
                        .iter()
                        .map(|g| format!("{g:x}"))
                        .collect::<Vec<_>>()
                        .join(":")
                };
                let s64 = self.segment("v6/64", &prefix(4));
                let s48 = self.segment("v6/48", &prefix(3));
                let s32 = self.segment("v6/32", &prefix(2));
                format!("{s64}:{s48}:{s32}:{suffix}")
            }
        }
    }

    /// The cloak of a host name (already checked, lowercase): one hash over
    /// the whole name, then the domain (two labels, three under a
    /// [`SECOND_LEVEL`] suffix), but always at least one label hashed.
    pub fn host(&self, host: &str) -> String {
        let labels: Vec<&str> = host.split('.').collect();
        let n = labels.len();
        let mut keep = 2;
        if n >= 2 && SECOND_LEVEL.contains(&labels[n - 2..].join(".").as_str()) {
            keep = 3;
        }
        let keep = keep.min(n - 1);
        let hash = self.segment("host", host);
        if keep == 0 {
            hash
        } else {
            format!("{hash}.{}", labels[n - keep..].join("."))
        }
    }
}

/// A random key for `[cloak] key`: 48 letters and digits.
pub fn generate_key() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut key = String::with_capacity(48);
    while key.len() < 48 {
        let mut byte = [0u8; 1];
        getrandom::fill(&mut byte).expect("the OS random number generator");
        // 248 = 4 × 62: no bias towards the first characters.
        if byte[0] < 248 {
            key.push(CHARS[byte[0] as usize % CHARS.len()] as char);
        }
    }
    key
}

/// Lowercase base32 (`a`–`z`, `2`–`7`) of whole 5-byte groups (8 characters
/// each; no padding needed).
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    debug_assert!(bytes.len().is_multiple_of(5));
    let mut out = String::new();
    for chunk in bytes.as_chunks::<5>().0 {
        let n = chunk.iter().fold(0u64, |n, &b| n << 8 | u64::from(b));
        for i in (0..8).rev() {
            out.push(ALPHABET[((n >> (i * 5)) & 31) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cloaker() -> Cloaker {
        Cloaker::new("test-key-test-key-test-key-0123", "ip")
    }

    #[test]
    fn base32_of_five_bytes() {
        assert_eq!(base32(&[0, 0, 0, 0, 0]), "aaaaaaaa");
        assert_eq!(base32(&[0xff; 5]), "77777777");
        // RFC 4648's "fooba" is MZXW6YTB in upper case.
        assert_eq!(base32(b"fooba"), "mzxw6ytb");
    }

    #[test]
    fn addresses() {
        let c = cloaker();
        let a = c.ip("198.51.100.7".parse().unwrap());
        let b = c.ip("198.51.100.8".parse().unwrap());
        let other = c.ip("198.52.1.1".parse().unwrap());
        assert_eq!(a.len(), 29, "{a}");
        assert!(a.ends_with(".ip"));
        let parts = |s: &str| s.split('.').map(String::from).collect::<Vec<_>>();
        let (pa, pb, po) = (parts(&a), parts(&b), parts(&other));
        assert_ne!(pa[0], pb[0], "different /32");
        assert_eq!(pa[1..], pb[1..], "same /24 and /16");
        assert_ne!(pa[1], po[1]);
        assert_ne!(pa[2], po[2]);
        // Same address, same cloak; IPv4-mapped is IPv4.
        assert_eq!(a, c.ip("::ffff:198.51.100.7".parse().unwrap()));
        // Another key, another cloak.
        let k2 = Cloaker::new("another-key-another-key-another", "ip");
        assert_ne!(a, k2.ip("198.51.100.7".parse().unwrap()));

        let v6 = c.ip("2001:db8:1:2:aaaa::1".parse().unwrap());
        let v6b = c.ip("2001:db8:1:2:bbbb::2".parse().unwrap());
        let v6c = c.ip("2001:db8:1:3::1".parse().unwrap());
        assert!(v6.ends_with(":ip"));
        assert_eq!(v6, v6b, "same /64");
        let (p6, p6c): (Vec<_>, Vec<_>) = (v6.split(':').collect(), v6c.split(':').collect());
        assert_ne!(p6[0], p6c[0], "different /64");
        assert_eq!(p6[1..], p6c[1..], "same /48 and /32");
    }

    #[test]
    fn host_names() {
        let c = cloaker();
        let h = c.host("foo.bar.example.net");
        assert!(h.ends_with(".example.net"), "{h}");
        assert_eq!(h.len(), 8 + ".example.net".len());
        assert_ne!(h, c.host("baz.bar.example.net"));
        assert!(c.host("dsl-1.example.co.uk").ends_with(".example.co.uk"));
        assert!(c.host("example.co.uk").ends_with(".co.uk"));
        assert!(c.host("mybouncer.net").ends_with(".net"));
        assert_eq!(c.host("mybouncer.net").split('.').count(), 2);
        assert_eq!(c.host("localhost").len(), 8);
        assert!(!c.host("localhost").contains('.'));
    }

    #[test]
    fn keys() {
        let (a, b) = (generate_key(), generate_key());
        assert_eq!(a.len(), 48);
        assert!(a.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_ne!(a, b);
    }
}
