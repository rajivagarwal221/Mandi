/// Why a value from outside the system was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("invalid email address")]
    InvalidEmail,
    #[error("password must be at least 10 characters")]
    PasswordTooShort,
    #[error("password must be at most 128 characters")]
    PasswordTooLong,
    #[error("shop name must be 1 to 80 characters")]
    InvalidShopName,
}
