//! Pure domain types and rules for Mandi. No I/O lives here.

mod error;
mod ids;
mod role;
mod shop;
mod user;

pub use error::DomainError;
pub use ids::{ShopId, UserId};
pub use role::{Permission, Role};
pub use shop::ShopName;
pub use user::{Email, Password};
