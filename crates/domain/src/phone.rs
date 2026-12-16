//! Indian mobile numbers, for finding friends (design §7.7). The customer app
//! and the API both use this, so a contact's number and an account's number
//! always turn into the same hash.

use sha2::{Digest, Sha256};

use crate::DomainError;

/// An Indian mobile number in its one standard form, `+919876543210`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone(String);

impl Phone {
    /// Reads a number however a person saved it: `098765 43210`,
    /// `+91-98765-43210` or `9876543210`.
    pub fn parse(raw: &str) -> Result<Phone, DomainError> {
        let mut digits = String::new();
        for c in raw.trim().chars() {
            match c {
                '0'..='9' => digits.push(c),
                '+' | ' ' | '-' | '(' | ')' | '.' | '\u{a0}' => {}
                _ => return Err(DomainError::InvalidPhone),
            }
        }
        // What may come before the ten digits: nothing, 0, 91, +91 or 0091.
        let ten = match digits.len() {
            10 => Some(digits.as_str()),
            11 => digits.strip_prefix('0'),
            12 => digits.strip_prefix("91"),
            14 => digits.strip_prefix("0091"),
            _ => None,
        };
        // "+98765 43210" is a number in Iran, not India.
        let abroad = raw.trim().starts_with('+') && digits.len() != 12;
        match ten {
            // Indian mobile numbers start with 6 to 9; landlines don't.
            Some(n) if !abroad && n.starts_with(['6', '7', '8', '9']) => {
                Ok(Phone(format!("+91{n}")))
            }
            _ => Err(DomainError::InvalidPhone),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The SHA-256 of the standard form, in hex. There are few enough phone
    /// numbers that this can be reversed, so treat it like the number itself:
    /// never store or log one.
    pub fn hash(&self) -> String {
        hex::encode(Sha256::digest(self.0.as_bytes()))
    }

    /// For showing someone their own number: `+91 ••••• •3210`.
    pub fn masked(&self) -> String {
        format!("+91 ••••• •{}", &self.0[self.0.len() - 4..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_of_writing_a_number_is_the_same_number() {
        for raw in [
            "9876543210",
            "09876543210",
            "+91 98765 43210",
            "+91-98765-43210",
            "0091 9876543210",
            "919876543210",
            " (098765) 43210 ",
        ] {
            assert_eq!(
                Phone::parse(raw).unwrap().as_str(),
                "+919876543210",
                "{raw}"
            );
        }
    }

    #[test]
    fn other_numbers_are_refused() {
        for raw in [
            "",
            "100",
            "1800 123 4567",   // toll-free
            "022 2345 6789",   // a Mumbai landline
            "+1 415 555 0100", // another country
            "+98765 43210",
            "98765432101",
            "98765abcde",
            "५८७६५४३२१०",
        ] {
            assert_eq!(Phone::parse(raw), Err(DomainError::InvalidPhone), "{raw}");
        }
    }

    #[test]
    fn hash_and_mask() {
        let p = Phone::parse("98765 43210").unwrap();
        // printf '+919876543210' | sha256sum
        assert_eq!(
            p.hash(),
            "f3a47ce5ce3d4ca8ad15225a245b2759022f79489f5c62719b8c9490f7aab90e"
        );
        assert_eq!(p.masked(), "+91 ••••• •3210");
    }
}
