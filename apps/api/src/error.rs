use adapters::pg::RepoError;
use auth::AuthError;
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

/// Every error the API returns. Each becomes `{"error": code, "message": text}`.
#[derive(Debug)]
pub enum ApiError {
    BadRequest(&'static str),
    Unauthorized,
    /// Failed login: the same answer for an unknown email and a wrong password.
    InvalidCredentials,
    Forbidden,
    /// The route is for platform admins.
    AdminOnly,
    NotFound,
    Conflict(&'static str),
    Unprocessable(&'static str),
    PayloadTooLarge(&'static str),
    UnsupportedMediaType,
    TooManyRequests,
    /// Over a daily limit.
    Limited(&'static str),
    ServiceUnavailable(&'static str),
    Internal,
}

impl ApiError {
    /// The JSON body the error would be sent as, for answers that report a
    /// problem inside a successful reply (a coupon on the cart page).
    pub fn body(&self) -> serde_json::Value {
        let code = self.parts().1;
        json!({ "error": code, "message": message(code) })
    }

    fn parts(&self) -> (StatusCode, &'static str) {
        match self {
            ApiError::BadRequest(code) => (StatusCode::BAD_REQUEST, code),
            ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
            ApiError::InvalidCredentials => (StatusCode::UNAUTHORIZED, "invalid_credentials"),
            ApiError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            ApiError::AdminOnly => (StatusCode::FORBIDDEN, "admin_only"),
            ApiError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            ApiError::Conflict(code) => (StatusCode::CONFLICT, code),
            ApiError::Unprocessable(code) => (StatusCode::UNPROCESSABLE_ENTITY, code),
            ApiError::PayloadTooLarge(code) => (StatusCode::PAYLOAD_TOO_LARGE, code),
            ApiError::ServiceUnavailable(code) => (StatusCode::SERVICE_UNAVAILABLE, code),
            ApiError::UnsupportedMediaType => {
                (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type")
            }
            ApiError::TooManyRequests => (StatusCode::TOO_MANY_REQUESTS, "too_many_attempts"),
            ApiError::Limited(code) => (StatusCode::TOO_MANY_REQUESTS, code),
            ApiError::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        }
    }
}

/// Human-readable text for each error code.
fn message(code: &str) -> &'static str {
    match code {
        "bad_id" => "That id is not valid.",
        "unauthorized" => "Please log in.",
        "invalid_credentials" => "Email or password is incorrect.",
        "forbidden" => "Your role in this shop doesn't allow that.",
        "admin_only" => "Only Mandi admins can do that.",
        "not_found" => "Not found.",
        "email_taken" => "An account with this email already exists.",
        "already_member" => "That person is already a member of this shop.",
        "invalid_email" => "Enter a valid email address.",
        "password_too_short" => "Password must be at least 10 characters.",
        "password_too_long" => "Password must be at most 128 characters.",
        "invalid_shop_name" => "Shop name must be 1 to 80 characters.",
        "cannot_add_owner" => "A shop has exactly one owner; add people as manager or staff.",
        "no_such_user" => "No Mandi account uses that email.",
        "invalid_body" => "The request body is missing fields or has the wrong types.",
        "unsupported_media_type" => "Send the body as JSON (Content-Type: application/json).",
        "too_many_attempts" => "Too many failed logins. Try again in 15 minutes.",
        "invalid_title" => "Product name must be 1 to 120 characters.",
        "description_too_long" => "Description must be at most 2000 characters.",
        "invalid_price" => "Price must be between ₹0.01 and ₹1,00,000.",
        "invalid_mrp" => {
            "MRP must be more than the price, and at most ₹1,00,000. Leave it empty if there is none."
        }
        "invalid_stars" => "Choose 1 to 5 stars.",
        "invalid_coupon" => {
            "A coupon needs a code of 3 to 20 letters or digits, a percent from 1 to 90 with a cap of ₹1 to ₹1,000, or free delivery, and an end date within a year."
        }
        "coupon_taken" => "A coupon with that code already exists.",
        "coupon_unknown" => "That coupon code isn't valid, or it has ended.",
        "coupon_used" => "You have already used this coupon.",
        "coupon_min_order" => "Add a little more to your cart to use this coupon.",
        "not_delivered" => "You can rate the shop once this order is delivered.",
        "invalid_attributes" => "Up to 20 details; names 1 to 40 characters, values up to 200.",
        "invalid_image" => "Upload a JPEG, PNG or WebP photo.",
        "image_too_large" => "Photos must be 5 MB or smaller.",
        "too_many_images" => "A product can have at most 5 photos.",
        "query_too_long" => "Search for at most 200 characters.",
        "catalog_unavailable" => "The catalog is offline right now. Try again soon.",
        "event_publish_failed" => "Saved, but search may be out of date. Save again to retry.",
        "out_of_stock" => "Not enough stock for something in your cart. Lower the quantity.",
        "cart_empty" => "Your cart is empty.",
        "invalid_quantity" => "Quantity must be 1 to 99 (0 removes it).",
        "invalid_stock" => "Stock must be a whole number from 0 to 1,00,000.",
        "money_unavailable" => "Payments are offline right now. Try again soon.",
        "payment_unavailable" => {
            "Couldn't start the payment. Your order was not placed; try again."
        }
        "bad_signature" => "That payment confirmation could not be verified.",
        "cannot_cancel" => "This order can't be cancelled now.",
        "not_paid" => "Only paid orders can be delivered.",
        "payment_unverified" => "Razorpay hasn't confirmed that payment yet. We'll keep checking.",
        "too_many_unpaid" => "You have 3 orders waiting for payment. Pay for or cancel one first.",
        "wrong_code" => "That isn't the customer's code. Ask them to read it from their order.",
        "code_locked" => "Too many wrong codes. Try again in 15 minutes.",
        "not_at_shop" => "Go to the shop first. If you're there, wait a moment for GPS.",
        "invalid_location" => "That isn't a point on the map.",
        "invalid_address" => "Enter the delivery address (up to 200 characters).",
        "outside_zone" => "That place is outside the area we deliver to from here.",
        "shop_no_location" => "This shop hasn't set its location yet, so it can't deliver.",
        "invalid_zone" => "A zone needs a name and an outline of 3 to 200 corners.",
        "zone_exists" => "A zone with this name already exists.",
        "invalid_rider_name" => "Enter your name (up to 80 characters).",
        "too_many_pings" => "Send at most 500 positions at a time.",
        "tracking_unavailable" => "Tracking is offline right now. Try again soon.",
        "on_delivery" => "Finish or hand back your current order first.",
        "offer_gone" => "This order has gone to someone else.",
        "not_accepted" => "Accept the order first.",
        "not_picked_up" => "Collect the order from the shop first.",
        "already_picked_up" => "You already have this order.",
        "order_cancelled" => "This order was cancelled.",
        "rider_assigned" => "A rider is delivering this order.",
        "invalid_name" => "Enter your name (up to 80 characters).",
        "name_needed" => "Add your name first, so people know who is asking.",
        "no_phone" => "Verify your phone number first.",
        "wrong_phone_code" => "That code is wrong or has run out. Get a new one from the bot.",
        "too_many_contacts" => "Send at most 2,000 contacts at a time.",
        "too_many_matches" => "You can check your contacts 3 times a day. Try again tomorrow.",
        "too_many_requests" => "You've sent a lot of friend requests today. Try again tomorrow.",
        "social_unavailable" => "Friends' picks are offline right now.",
        "inbox_unavailable" => "Your inbox is offline right now. Orders still work.",
        "bad_page" => "That page doesn't exist. Open the inbox again.",
        "not_held" => "Someone has already decided on this order, or it has ended.",
        "invalid_reason" => "Say why, in up to 200 characters.",
        "insight_unavailable" => {
            "This report is offline right now. Orders and payments still work."
        }
        "too_many_sales" => "Send at most 50 sales at a time.",
        "invalid_count" => "That isn't a stock count.",
        "count_too_large" => "This stock count has grown too large. Finish it and start another.",
        "count_unavailable" => "Stock counts are offline right now. Try again soon.",
        "count_empty" => "Nobody has counted anything yet.",
        "invalid_dates" => "Choose a start and end day, at most 92 days apart.",
        _ => "Something went wrong on our side.",
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = self.parts();
        (
            status,
            Json(json!({ "error": code, "message": message(code) })),
        )
            .into_response()
    }
}

impl From<RepoError> for ApiError {
    fn from(err: RepoError) -> Self {
        match err {
            RepoError::EmailTaken => ApiError::Conflict("email_taken"),
            RepoError::AlreadyMember => ApiError::Conflict("already_member"),
            RepoError::OutOfStock => ApiError::Conflict("out_of_stock"),
            RepoError::ZoneExists => ApiError::Conflict("zone_exists"),
            RepoError::InvalidZone => ApiError::Unprocessable("invalid_zone"),
            RepoError::RiderAssigned => ApiError::Conflict("rider_assigned"),
            RepoError::TooManyUnpaid => ApiError::Conflict("too_many_unpaid"),
            RepoError::CouponTaken => ApiError::Conflict("coupon_taken"),
            RepoError::CouponUsed => ApiError::Conflict("coupon_used"),
            RepoError::OnDelivery => ApiError::Conflict("on_delivery"),
            RepoError::NotFound => ApiError::NotFound,
            RepoError::Db(e) => {
                tracing::error!(error = %e, "database error");
                ApiError::Internal
            }
        }
    }
}

impl From<AuthError> for ApiError {
    fn from(err: AuthError) -> Self {
        tracing::error!(error = %err, "auth backend error");
        ApiError::Internal
    }
}

impl From<redis::RedisError> for ApiError {
    fn from(err: redis::RedisError) -> Self {
        tracing::error!(error = %err, "redis error");
        ApiError::Internal
    }
}

/// Engine failures in the catalog adapters (MongoDB, Garage, Meilisearch).
impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        tracing::error!(error = %err, "backend error");
        ApiError::Internal
    }
}
