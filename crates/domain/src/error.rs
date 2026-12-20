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
    #[error("product title must be 1 to 120 characters")]
    InvalidTitle,
    #[error("description must be at most 2000 characters")]
    DescriptionTooLong,
    #[error("price must be between 1 paisa and ₹1,00,000")]
    InvalidPrice,
    #[error("MRP must be more than the price, and at most ₹1,00,000")]
    InvalidMrp,
    #[error("at most 20 attributes; names 1 to 40 characters, values at most 200")]
    InvalidAttributes,
    #[error("quantity must be 1 to 99")]
    InvalidQuantity,
    #[error("location is not a point on the map")]
    InvalidLocation,
    #[error("address must be 1 to 200 characters")]
    InvalidAddress,
    #[error("not an Indian mobile number")]
    InvalidPhone,
    #[error("coupon code or terms are not valid")]
    InvalidCoupon,
}
