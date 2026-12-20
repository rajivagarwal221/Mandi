//! Pure domain types and rules for Mandi. No I/O lives here.

mod counter;
mod coupon;
mod delivery;
mod error;
mod event;
mod geo;
mod ids;
mod notice;
mod order;
mod phone;
mod product;
mod query;
mod role;
mod shop;
mod user;

pub use counter::{CounterSale, PaidBy, SaleLine};
pub use coupon::{Coupon, CouponCode, MAX_ITEMS_OFF_PAISE, MIN_TOTAL_PAISE, Refusal};
pub use delivery::{DeliveryStatus, DropOff, OFFER_SECS, REOFFER_MINUTES};
pub use error::DomainError;
pub use event::{
    CUSTOMER_LINKED, DELIVERY_ASSIGNED, DELIVERY_RELEASED, Event, ORDER_APPROVED, ORDER_CANCELLED,
    ORDER_DELIVERED, ORDER_EXPIRED, ORDER_OUT_FOR_DELIVERY, ORDER_PAID, ORDER_PLACED,
    PRODUCT_DELETED, PRODUCT_UPSERTED, RIDER_OFF_DUTY, RIDER_ON_DUTY, SOCIAL_ASKED,
    SOCIAL_BEFRIENDED, SOCIAL_ORDERED, SOCIAL_SHARING, SOCIAL_UNFRIENDED, USER_FLAGGED,
    USER_UNFLAGGED,
};
pub use geo::{LatLon, Ping};
pub use ids::{ShopId, UserId, ZoneId};
pub use notice::NoticeKind;
pub use order::{
    COMMISSION_PERCENT, DELIVERY_FEE_PAISE, OrderId, OrderStatus, Quantity, Split, split,
    split_with_promo,
};
pub use phone::Phone;
pub use product::{
    Attributes, Description, Mrp, PricePaise, Product, ProductDeleted, ProductId, ProductTitle,
};
pub use query::{Budget, GLOSSARY, split_budget, to_english};
pub use role::{Permission, Role};
pub use shop::ShopName;
pub use user::{Email, Password};
