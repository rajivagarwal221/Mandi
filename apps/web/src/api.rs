//! Calls to the Mandi API on the same origin. The session cookie travels
//! automatically, so nothing here handles tokens.

use gloo_net::http::{Request, Response};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::map::{Area, Point};

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Me {
    pub email: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Shop {
    pub id: String,
    pub name: String,
    pub role: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Product {
    pub id: String,
    pub title: String,
    pub description: String,
    pub price_paise: i64,
    /// The printed MRP, always above the price; `None` when the shop gave none.
    #[serde(default)]
    pub mrp_paise: Option<i64>,
    pub images: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Hit {
    pub id: String,
    pub shop_id: String,
    pub title: String,
    pub price_paise: i64,
    /// The printed MRP, always above the price; `None` when the shop gave none.
    #[serde(default)]
    pub mrp_paise: Option<i64>,
    pub image: Option<String>,
    /// False when it is only close in meaning.
    pub by_words: bool,
}

/// One product on a shop's public page, with what's on the shelf.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct StoreProduct {
    pub id: String,
    pub title: String,
    pub description: String,
    pub price_paise: i64,
    /// The printed MRP, always above the price; `None` when the shop gave none.
    #[serde(default)]
    pub mrp_paise: Option<i64>,
    pub images: Vec<String>,
    pub stock: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct StoreShop {
    pub id: String,
    pub name: String,
    /// `None` until the shop says where it is; it can't take orders before that.
    pub location: Option<Point>,
    /// The zones it delivers in.
    pub zones: Vec<Area>,
    #[serde(default)]
    pub rating: Rating,
}

/// A shop's stars: the average of `count` ratings from delivered orders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Rating {
    pub average: f64,
    pub count: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DropOff {
    pub address: String,
    pub at: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct LastSeen {
    pub at: Point,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LateOrder {
    pub order_id: String,
    pub area: String,
    pub minutes: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Late {
    pub late_after_minutes: i64,
    pub orders: Vec<LateOrder>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct HourSales {
    pub hour: u8,
    pub paise: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AreaSales {
    pub area: String,
    pub orders: u64,
    pub paise: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ProductSales {
    pub title: String,
    pub qty: u64,
    pub paise: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Sales {
    pub orders: u64,
    pub paise: i64,
    pub by_hour: Vec<HourSales>,
    pub by_area: Vec<AreaSales>,
    pub by_product: Vec<ProductSales>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AreaNow {
    pub area: String,
    pub orders_last_hour: i64,
    pub late: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct RidersNow {
    pub free: i64,
    pub busy: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AdminView {
    pub areas: Vec<AreaNow>,
    pub riders: RidersNow,
}

/// An order waiting for an admin's decision.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Held {
    pub order_id: String,
    pub email: String,
    pub shop_name: String,
    pub total_paise: i64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Flag {
    pub user_id: String,
    pub email: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Friend {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Asking {
    pub id: String,
    pub name: String,
    pub email: String,
}

/// Your friends, and your own settings about them.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Friends {
    pub name: Option<String>,
    /// Only its last digits.
    pub phone: Option<String>,
    pub discoverable: bool,
    pub share_orders: bool,
    pub telegram: Option<String>,
    pub friends: Vec<Friend>,
    pub asking: Vec<Asking>,
}

/// A contact who agreed to be found.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Match {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct FriendsPick {
    pub shop_id: String,
    pub shop: String,
    pub friend: String,
    pub others: usize,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CirclePick {
    pub shop_id: String,
    pub shop: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Picks {
    pub friends: Vec<FriendsPick>,
    pub circle: Vec<CirclePick>,
}

/// One entry in the inbox.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Told {
    pub at: String,
    pub text: String,
    pub link: String,
    pub new: bool,
}

/// A friend who shares got an order.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Happened {
    pub at: String,
    pub friend: String,
    pub shop_id: String,
    pub shop: String,
}

/// Part of a long list, and where the next part starts.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Unread {
    pub count: usize,
}

/// What the customer's map shows.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Tracking {
    pub status: String,
    /// To read out when the order arrives; `None` once it has.
    pub code: Option<String>,
    pub delivery: Option<String>,
    pub rider: Option<String>,
    pub position: Option<LastSeen>,
    pub route: Vec<Point>,
    pub shop: Option<Point>,
    pub drop_off: Option<DropOff>,
    pub zone: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Store {
    pub shop: StoreShop,
    pub products: Vec<StoreProduct>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CartLine {
    pub product_id: String,
    pub title: String,
    pub price_paise: i64,
    pub qty: u32,
    pub image: Option<String>,
    pub stock: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CartView {
    pub lines: Vec<CartLine>,
    pub subtotal_paise: i64,
    pub delivery_paise: i64,
    /// Off the total from a coupon, paid by Mandi.
    #[serde(default)]
    pub discount_paise: i64,
    pub total_paise: i64,
    /// The coupon the cart was priced with, once the server accepted it.
    #[serde(default)]
    pub coupon: Option<String>,
    /// Why the coupon asked for can't be used.
    #[serde(default)]
    pub coupon_error: Option<Problem>,
}

/// An error the server reports inside a successful reply.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Problem {
    pub message: String,
}

/// A coupon: customers see the running ones; admins see them all.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Offer {
    pub code: String,
    pub percent_off: i64,
    pub max_off_paise: i64,
    pub min_subtotal_paise: i64,
    pub free_delivery: bool,
    pub ends_at: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub uses: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct OrderLine {
    pub title: String,
    pub price_paise: i64,
    pub qty: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Order {
    pub id: String,
    pub shop_id: String,
    pub status: String,
    pub subtotal_paise: i64,
    pub delivery_paise: i64,
    #[serde(default)]
    pub discount_paise: i64,
    #[serde(default)]
    pub coupon_code: Option<String>,
    pub total_paise: i64,
    pub payment_url: Option<String>,
    pub drop_off: Option<DropOff>,
    pub created_at: String,
    pub lines: Vec<OrderLine>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Checkout {
    pub order: Order,
    /// `None` when Mandi wants to look at the order first.
    pub payment_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Balance {
    pub pending: i64,
    pub posted: i64,
}

/// Sales made at the shop's own counter.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Counter {
    pub today: Takings,
    pub latest: Vec<CounterSale>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Takings {
    pub sales: i64,
    pub cash_paise: i64,
    pub upi_paise: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CounterSale {
    pub sold_at: String,
    pub paid_by: String,
    pub total_paise: i64,
    pub items: String,
    pub short: Option<String>,
}

/// A failed call: the HTTP status (0 when the server couldn't be reached)
/// and a message fit to show the person.
#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    pub fn local(message: &str) -> ApiError {
        ApiError {
            status: 0,
            message: message.to_owned(),
        }
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    message: String,
}

fn unreachable(_: gloo_net::Error) -> ApiError {
    ApiError::local("Can't reach Mandi. Check your connection and try again.")
}

async fn error_from(res: &Response) -> ApiError {
    let status = res.status();
    let message = match res.json::<ErrorBody>().await {
        Ok(body) => body.message,
        Err(_) => format!("Something went wrong ({status}). Try again."),
    };
    ApiError { status, message }
}

async fn read<T: DeserializeOwned>(res: Response) -> Result<T, ApiError> {
    if !res.ok() {
        return Err(error_from(&res).await);
    }
    res.json::<T>()
        .await
        .map_err(|_| ApiError::local("The server sent a reply this page doesn't understand."))
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    read(Request::get(path).send().await.map_err(unreachable)?).await
}

pub async fn post<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, ApiError> {
    let req = Request::post(path).json(body).map_err(unreachable)?;
    read(req.send().await.map_err(unreachable)?).await
}

pub async fn patch<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Result<T, ApiError> {
    let req = Request::patch(path).json(body).map_err(unreachable)?;
    read(req.send().await.map_err(unreachable)?).await
}

/// For calls that answer 204 No Content (logout, delete).
async fn no_content(req: Request) -> Result<(), ApiError> {
    let res = req.send().await.map_err(unreachable)?;
    if res.ok() {
        Ok(())
    } else {
        Err(error_from(&res).await)
    }
}

/// POST with no body, for actions like cancel and deliver.
pub async fn act<T: DeserializeOwned>(path: &str) -> Result<T, ApiError> {
    read(Request::post(path).send().await.map_err(unreachable)?).await
}

/// POST a JSON body to a call that answers 204 No Content.
pub async fn post_empty<B: Serialize>(path: &str, body: &B) -> Result<(), ApiError> {
    no_content(Request::post(path).json(body).map_err(unreachable)?).await
}

/// PUT a JSON body to a call that answers 204 No Content.
pub async fn put<B: Serialize>(path: &str, body: &B) -> Result<(), ApiError> {
    no_content(Request::put(path).json(body).map_err(unreachable)?).await
}

pub async fn logout() -> Result<(), ApiError> {
    no_content(Request::post("/auth/logout").build().map_err(unreachable)?).await
}

pub async fn delete(path: &str) -> Result<(), ApiError> {
    no_content(Request::delete(path).build().map_err(unreachable)?).await
}

/// Sends one photo as the multipart field `file`.
pub async fn upload<T: DeserializeOwned>(path: &str, file: web_sys::File) -> Result<T, ApiError> {
    let form = web_sys::FormData::new()
        .map_err(|_| ApiError::local("This browser can't upload files."))?;
    form.append_with_blob_and_filename("file", &file, &file.name())
        .map_err(|_| ApiError::local("Couldn't read that file."))?;
    let req = Request::post(path).body(form).map_err(unreachable)?;
    read(req.send().await.map_err(unreachable)?).await
}
