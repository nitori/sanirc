//! Password hashing (argon2id), for operators and services' accounts. Slow
//! on purpose: only ever called inside jobs, never on the core thread.

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};

/// How expensive new hashes are. Verification uses whatever cost the stored
/// hash records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashCost {
    /// argon2's recommended defaults (19 MiB, 2 passes).
    Default,
    /// The minimum, for tests.
    Test,
}

fn hasher(cost: HashCost) -> Argon2<'static> {
    let params = match cost {
        HashCost::Default => Params::default(),
        HashCost::Test => Params::new(Params::MIN_M_COST, Params::MIN_T_COST, 1, None)
            .expect("valid minimum parameters"),
    };
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// A PHC string (`$argon2id$…`) with a fresh random salt.
pub fn hash(password: &str, cost: HashCost) -> String {
    let salt = SaltString::generate(&mut OsRng);
    hasher(cost)
        .hash_password(password.as_bytes(), &salt)
        .expect("hashing with valid parameters")
        .to_string()
}

/// Whether `password` matches `stored` (a PHC string).
pub fn verify(password: &str, stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let h = hash("correct horse", HashCost::Test);
        assert!(h.starts_with("$argon2id$"));
        assert!(verify("correct horse", &h));
        assert!(!verify("wrong horse", &h));
        assert!(!verify("correct horse", "not a hash"));
        assert_ne!(h, hash("correct horse", HashCost::Test), "salted");
    }
}
