//! A shop's public page: browse, fill a cart, check out and pay (design §7.2).

use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use leptos_router::hooks::use_params_map;
use serde_json::json;

use super::{ErrorLine, Notice, OffTag, Photo, Price, coupons::Offers, friends::ShareShop};
use crate::{
    api, haptics,
    icons::{Glyph, Icon},
    map::{Map, Pin, Point, Scene, locate},
    money,
};

#[component]
pub fn StorePage() -> impl IntoView {
    let params = use_params_map();
    let shop_id = move || params.read().get("id").unwrap_or_default();
    let store = LocalResource::new(move || {
        let id = shop_id();
        async move { api::get::<api::Store>(&format!("/shops/{id}/catalog")).await }
    });
    // The coupon code the customer chose; the server says whether it applies.
    let coupon = RwSignal::new(None::<String>);
    let cart = LocalResource::new(move || {
        let id = shop_id();
        let path = match coupon.get() {
            Some(c) => format!(
                "/cart/{id}?coupon={}",
                String::from(js_sys::encode_uri_component(&c))
            ),
            None => format!("/cart/{id}"),
        };
        async move { api::get::<api::CartView>(&path).await }
    });
    let error = RwSignal::new(None::<String>);
    // Sets a line's quantity (0 removes it) and reloads the cart.
    let set_qty = Callback::new(move |(pid, qty): (String, u32)| {
        let path = format!("/cart/{}", shop_id());
        error.set(None);
        spawn_local(async move {
            match api::put(&path, &json!({ "product_id": pid, "qty": qty })).await {
                Ok(()) => cart.refetch(),
                Err(e) => {
                    haptics::stop();
                    error.set(Some(if e.status == 401 {
                        "Log in to add to your cart.".into()
                    } else {
                        e.message
                    }));
                }
            }
        });
    });
    let in_cart = move |pid: &str| -> u32 {
        cart.get()
            .and_then(|c| c.ok())
            .and_then(|c| c.lines.into_iter().find(|l| l.product_id == pid))
            .map_or(0, |l| l.qty)
    };

    view! {
        <section>
            {move || match store.get() {
                None => view! { <Notice>"Loading shop…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(s)) => view! {
                    <div class="hero" aria-hidden="true"><Glyph icon=Icon::Store/></div>
                    <div class="shophead rise">
                        <h1>{s.shop.name.clone()}</h1>
                        <div class="chips">
                            {if s.shop.location.is_some() {
                                view! { <span class="chip open">"Delivers nearby"</span> }.into_any()
                            } else {
                                view! { <span class="chip">"Not delivering yet"</span> }.into_any()
                            }}
                            {if s.shop.rating.count > 0 {
                                view! {
                                    <span class="chip stars" aria-label=format!("Rated {:.1} out of 5 by {} customers", s.shop.rating.average, s.shop.rating.count)>
                                        "★ " {format!("{:.1}", s.shop.rating.average)}
                                        <span class="muted">{format!(" ({})", s.shop.rating.count)}</span>
                                    </span>
                                }.into_any()
                            } else {
                                view! { <span class="chip">"No ratings yet"</span> }.into_any()
                            }}
                            <span class="chip">{things(s.products.len())}</span>
                        </div>
                        <ShareShop id=s.shop.id.clone() name=s.shop.name.clone()/>
                    </div>
                    {move || error.get().map(|m| view! {
                        <p class="error" role="alert">{m} " " <a href="/login">"Log in"</a></p>
                    })}
                    {if s.products.is_empty() {
                        view! { <Notice>"This shop has nothing for sale yet."</Notice> }.into_any()
                    } else {
                        view! {
                            <ul class="grid">
                                {s.products.into_iter().enumerate().map(|(i, p)| {
                                    let stock = p.stock;
                                    let pid = StoredValue::new(p.id.clone());
                                    let qty = move || pid.with_value(|id| in_cart(id));
                                    let set = move |n: u32| set_qty.run((pid.get_value(), n));
                                    let title = p.title.clone();
                                    view! {
                                        <li class="card rise" style=format!("animation-delay:{}ms", 30 * i.min(10))>
                                            <div class="pic" class:gone=stock <= 0>
                                                <Photo key=p.images.first().cloned() alt=p.title.clone()/>
                                                <OffTag price=p.price_paise mrp=p.mrp_paise/>
                                                {(stock <= 0).then(|| view! { <span class="soldout">"Out of stock"</span> })}
                                            </div>
                                            <h3>{p.title}</h3>
                                            {(!p.description.trim().is_empty()).then(|| view! {
                                                <p class="desc">{p.description.clone()}</p>
                                            })}
                                            {(stock > 0).then(|| view! { <p class="muted">{format!("{stock} in stock")}</p> })}
                                            <div class="foot">
                                                <Price price=p.price_paise mrp=p.mrp_paise/>
                                                {move || match qty() {
                                                    0 => view! {
                                                        <button class="add" disabled=stock <= 0
                                                            aria-label=format!("Add {title} to cart")
                                                            on:click=move |_| set(1)>
                                                            "Add" <Glyph icon=Icon::Plus/>
                                                        </button>
                                                    }.into_any(),
                                                    n => view! { <Stepper qty=n stock=stock set=Callback::new(set)/> }.into_any(),
                                                }}
                                            </div>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any()
                    }}
                    <CartPanel shop=s.shop cart=cart set_qty=set_qty coupon=coupon/>
                }.into_any(),
            }}
        </section>
    }
}

#[component]
fn CartPanel(
    shop: api::StoreShop,
    cart: LocalResource<Result<api::CartView, api::ApiError>>,
    set_qty: Callback<(String, u32)>,
    coupon: RwSignal<Option<String>>,
) -> impl IntoView {
    let path = format!("/cart/{}/checkout", shop.id);
    let address = RwSignal::new(String::new());
    let home = RwSignal::new(None::<Point>);
    let checkout = Action::new_local(move |(): &()| {
        let path = path.clone();
        let (address, home) = (address.get_untracked(), home.get_untracked());
        // Only a coupon the server accepted on this cart; checkout checks it again.
        let accepted = cart
            .get_untracked()
            .and_then(Result::ok)
            .and_then(|c| c.coupon);
        async move {
            let Some(p) = home else {
                return Err(api::ApiError::local("Tap the map to show where you are."));
            };
            let body =
                json!({ "address": address, "lat": p.lat, "lon": p.lon, "coupon": accepted });
            api::post::<_, api::Checkout>(&path, &body).await
        }
    });
    let shop = StoredValue::new(shop);
    // Off to Razorpay's payment page; it sends the browser back to the order.
    // An order Mandi wants to look at first has no payment page yet.
    Effect::new(move |_| {
        if let Some(Ok(c)) = checkout.value().get() {
            let next = c
                .payment_url
                .unwrap_or_else(|| format!("/orders/{}", c.order.id));
            haptics::done();
            let _ = window().location().set_href(&next);
        }
    });

    view! {
        <div class="panel stack" id="cart">
            <h2>"Your cart"</h2>
            {move || match cart.get() {
                None => view! { <Notice>"Loading cart…"</Notice> }.into_any(),
                Some(Err(e)) if e.status == 401 => view! {
                    <p class="notice"><a href="/login">"Log in"</a> " to buy from this shop."</p>
                }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(c)) if c.lines.is_empty() => {
                    view! { <Notice>"Your cart is empty. Tap “Add to cart” on something above."</Notice> }.into_any()
                }
                Some(Ok(c)) => view! {
                    <ul class="list">
                        {c.lines.clone().into_iter().map(|l| {
                            let pid = StoredValue::new(l.product_id.clone());
                            let qty = l.qty;
                            view! {
                                <li class="line">
                                    <span class="grow">{l.title}<br/>
                                        <span class="muted">{money::rupees(l.price_paise * i64::from(qty))}</span>
                                    </span>
                                    <Stepper qty=qty stock=l.stock
                                        set=Callback::new(move |n| set_qty.run((pid.get_value(), n)))/>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                    <CouponBox coupon=coupon cart=c.clone()/>
                    <Bill cart=c.clone()/>
                    <a class="cartbar" href="#cart" aria-label=format!("Your cart: {}, {}. Go to the cart", items(&c), money::rupees(c.total_paise))>
                        <span>{items(&c)} " · " {money::rupees(c.total_paise)}</span>
                        <span>"View cart" <Glyph icon=Icon::Arrow/></span>
                    </a>
                    {shop.with_value(|s| match s.location {
                        None => view! {
                            <Notice>"This shop hasn't set its location yet, so it can't deliver."</Notice>
                        }.into_any(),
                        Some(_) => view! {
                            <DropOffPicker shop=s.clone() address=address home=home/>
                            <button on:click=move |_| { checkout.dispatch(()); }
                                disabled=move || checkout.pending().get() || home.get().is_none() || address.with(|a| a.trim().is_empty())>
                                {move || if checkout.pending().get() { "Opening payment…" } else { "Pay with Razorpay" }}
                            </button>
                        }.into_any(),
                    })}
                }.into_any(),
            }}
            {move || match checkout.value().get() {
                Some(Err(e)) => Some(view! { <ErrorLine message=e.message/> }),
                _ => None,
            }}
        </div>
    }
}

/// − n + for one thing in the cart. The + stops at what's on the shelf.
#[component]
fn Stepper(qty: u32, stock: i64, set: Callback<u32>) -> impl IntoView {
    view! {
        <span class="stepper pop">
            <button aria-label="One less" on:click=move |_| set.run(qty - 1)>"−"</button>
            <output aria-live="polite">{qty}</output>
            <button aria-label="One more" disabled={i64::from(qty) >= stock || qty >= 99}
                on:click=move |_| set.run(qty + 1)>"+"</button>
        </span>
    }
}

/// Every rupee, before payment. Anything the server adds beyond items and
/// delivery shows here by amount, so nothing can appear only at payment.
#[component]
fn Bill(cart: api::CartView) -> impl IntoView {
    let other = cart.total_paise - cart.subtotal_paise - cart.delivery_paise + cart.discount_paise;
    view! {
        <dl class="bill">
            <dt>"Items"</dt><dd>{money::rupees(cart.subtotal_paise)}</dd>
            <dt>"Delivery"</dt><dd>{money::rupees(cart.delivery_paise)}</dd>
            {(cart.discount_paise > 0).then(|| view! {
                <dt class="save">{format!("Coupon {}, paid by Mandi", cart.coupon.clone().unwrap_or_default())}</dt>
                <dd class="save">{format!("−{}", money::rupees(cart.discount_paise))}</dd>
            })}
            <dt>"Other fees"</dt><dd>{if other == 0 { "None".to_owned() } else { money::rupees(other) }}</dd>
            <dt class="total">"You pay"</dt><dd class="total">{money::rupees(cart.total_paise)}</dd>
        </dl>
        <p class="muted">"This is every rupee. Nothing is added at payment, and nothing is ticked for you."</p>
    }
}

fn items(c: &api::CartView) -> String {
    match c.lines.iter().map(|l| l.qty).sum::<u32>() {
        1 => "1 item".to_owned(),
        n => format!("{n} items"),
    }
}

fn things(n: usize) -> String {
    match n {
        1 => "1 thing for sale".to_owned(),
        n => format!("{n} things for sale"),
    }
}

/// Where to bring the order: an address to read and a point on the map.
#[component]
fn DropOffPicker(
    shop: api::StoreShop,
    address: RwSignal<String>,
    home: RwSignal<Option<Point>>,
) -> impl IntoView {
    let error = RwSignal::new(None::<&'static str>);
    let shop_at = shop.location;
    let zones = shop.zones;
    let scene = Memo::new(move |_| {
        let mut pins: Vec<_> = shop_at.map(|p| (Pin::Shop, p)).into_iter().collect();
        pins.extend(home.get().map(|p| (Pin::Home, p)));
        Scene {
            zones: zones.clone(),
            route: Vec::new(),
            pins,
        }
    });
    let pick = Callback::new(move |p: Point| {
        error.set(None);
        home.set(Some(p));
    });
    let found = Callback::new(move |r: Result<Point, &'static str>| match r {
        Ok(p) => pick.run(p),
        Err(m) => error.set(Some(m)),
    });

    view! {
        <label>"Delivery address"
            <input maxlength="200" autocomplete="street-address" placeholder="Flat, building, street"
                prop:value=move || address.get()
                on:input=move |ev| address.set(event_target_value(&ev))/>
        </label>
        <p class="muted">"Tap the map where you are. The outline is the area this shop delivers to."</p>
        <Map scene=scene label="Delivery area. Tap to choose your location." on_pick=pick/>
        <button type="button" class="secondary" on:click=move |_| locate(found)>"Use my location"</button>
        {move || error.get().map(|m| view! { <ErrorLine message=m.to_owned()/> })}
    }
}

/// A code box and the running offers. The cart is priced again with the
/// code; the server decides whether it applies and says why not.
#[component]
fn CouponBox(coupon: RwSignal<Option<String>>, cart: api::CartView) -> impl IntoView {
    let typed = RwSignal::new(coupon.get_untracked().unwrap_or_default());
    let apply = Callback::new(move |code: String| {
        let code = code.trim().to_uppercase();
        typed.set(code.clone());
        coupon.set((!code.is_empty()).then_some(code));
    });
    let on_submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        apply.run(typed.get_untracked());
    };
    let applied = Signal::derive(move || coupon.get());
    view! {
        <div class="couponbox stack">
            <Offers applied=applied apply=apply/>
            {match (&cart.coupon, &cart.coupon_error) {
                (Some(code), _) => view! {
                    <p class="applied" role="status">
                        <span>{format!("{code} applied: you save {}", money::rupees(cart.discount_paise))}</span>
                        <button type="button" class="link" on:click=move |_| {
                            typed.set(String::new());
                            coupon.set(None);
                        }>"Remove"</button>
                    </p>
                }.into_any(),
                (None, err) => view! {
                    <form class="row tight" on:submit=on_submit>
                        <input aria-label="Coupon code" placeholder="Coupon code" maxlength="20"
                            autocapitalize="characters"
                            prop:value=move || typed.get()
                            on:input=move |ev| typed.set(event_target_value(&ev))/>
                        <button type="submit" class="secondary small">"Apply"</button>
                    </form>
                    {err.clone().map(|e| view! { <ErrorLine message=e.message/> })}
                }.into_any(),
            }}
        </div>
    }
}
