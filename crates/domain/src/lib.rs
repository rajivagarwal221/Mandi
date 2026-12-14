//! Pure domain types and rules for Mandi. No I/O lives here.

mod error;
mod event;
mod ids;
mod product;
mod role;
mod shop;
mod user;

pub use error::DomainError;
pub use event::{Event, PRODUCT_DELETED, PRODUCT_UPSERTED};
pub use ids::{ShopId, UserId};
pub use product::{
    Attributes, Description, PricePaise, Product, ProductDeleted, ProductId, ProductTitle,
};
pub use role::{Permission, Role};
pub use shop::ShopName;
pub use user::{Email, Password};
