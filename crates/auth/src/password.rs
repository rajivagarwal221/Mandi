//! Argon2id password hashing (the crate's default parameters).

use std::sync::LazyLock;

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use domain::Password;

use crate::AuthError;

/// Hashes a password into a PHC string (`$argon2id$v=19$...`) with a fresh random salt.
pub fn hash(p: &Password) -> Result<String, AuthError> {
    Argon2::default()
        .hash_password(p.expose().as_bytes())
        .map(|h| h.to_string())
        .map_err(|_| AuthError::Hash)
}

/// True only when `p` matches the PHC string. A malformed hash is `false`, never a panic.
pub fn verify(p: &Password, phc: &str) -> bool {
    match PasswordHash::new(phc) {
        Ok(parsed) => Argon2::default()
            .verify_password(p.expose().as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// A real hash of a throwaway password, built once.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    let p = Password::parse("mandi-dummy-password").expect("dummy password is valid");
    hash(&p).expect("hashing the dummy password works")
});

/// Does the same work as a real check, so a login for an unknown email takes
/// as long as a wrong password and can't reveal which emails exist.
pub fn verify_dummy(p: &Password) {
    let _ = verify(p, &DUMMY_HASH);
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::Password;

    fn pw(s: &str) -> Password {
        Password::parse(s).unwrap()
    }

    #[test]
    fn hash_then_verify() {
        let phc = hash(&pw("correct horse")).unwrap();
        assert!(verify(&pw("correct horse"), &phc));
        assert!(!verify(&pw("wrong horse!"), &phc));
    }

    #[test]
    fn verify_bad_hash_is_false() {
        assert!(!verify(&pw("correct horse"), "not-a-hash"));
    }

    #[test]
    fn hashes_are_salted() {
        assert_ne!(
            hash(&pw("same password")).unwrap(),
            hash(&pw("same password")).unwrap()
        );
    }
}
