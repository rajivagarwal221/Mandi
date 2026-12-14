use std::fmt;

use crate::DomainError;

const EMAIL_MAX: usize = 254;
const PASSWORD_MIN: usize = 10;
const PASSWORD_MAX: usize = 128;

/// An email address, trimmed and lowercased, so "Priya@X.com " and
/// "priya@x.com" are the same account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Email(String);

impl Email {
    pub fn parse(raw: &str) -> Result<Email, DomainError> {
        let email = raw.trim().to_lowercase();
        let valid = email.chars().count() <= EMAIL_MAX
            && !email.chars().any(char::is_whitespace)
            && match email.split_once('@') {
                Some((local, domain)) => {
                    !local.is_empty() && !domain.contains('@') && domain.contains('.')
                }
                None => false,
            };
        if valid {
            Ok(Email(email))
        } else {
            Err(DomainError::InvalidEmail)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A plaintext password on its way to being hashed. Never trimmed, and its
/// `Debug` output never shows the value.
#[derive(Clone)]
pub struct Password(String);

impl Password {
    pub fn parse(raw: &str) -> Result<Password, DomainError> {
        match raw.chars().count() {
            n if n < PASSWORD_MIN => Err(DomainError::PasswordTooShort),
            n if n > PASSWORD_MAX => Err(DomainError::PasswordTooLong),
            _ => Ok(Password(raw.to_owned())),
        }
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(***)")
    }
}

#[cfg(test)]
mod tests {
    use crate::{DomainError, Email, Password};

    #[test]
    fn email_is_normalised() {
        assert_eq!(
            Email::parse("  Priya@X.com ").unwrap().as_str(),
            "priya@x.com"
        );
    }

    #[test]
    fn email_rejects_garbage() {
        for bad in ["", "priya", "@x.com", "priya@", "priya@x", "a@b@c.com"] {
            assert_eq!(Email::parse(bad), Err(DomainError::InvalidEmail), "{bad}");
        }
    }

    #[test]
    fn password_bounds() {
        assert_eq!(
            Password::parse("short").unwrap_err(),
            DomainError::PasswordTooShort
        );
        assert!(Password::parse("tenchars!!").is_ok());
        assert_eq!(
            Password::parse(&"x".repeat(129)).unwrap_err(),
            DomainError::PasswordTooLong
        );
    }

    #[test]
    fn password_debug_hides_value() {
        assert_eq!(
            format!("{:?}", Password::parse("supersecret1").unwrap()),
            "Password(***)"
        );
    }
}
