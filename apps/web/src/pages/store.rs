//! A shop's public page: browse, fill a cart, check out and pay (design §7.2).

use leptos::{prelude::*, task::spawn_local};
use leptos_router::hooks::use_params_map;
use serde_json::json;

use super::{ErrorLine, Notice, Photo, friends::ShareShop};
use crate::{
    api,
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
    let cart = LocalResource::new(move || {
        let id = shop_id();
        async move { api::get::<api::CartView>(&format!("/cart/{id}")).await }
    });
    let error = RwSignal::new(None::<String>);
    // Sets a line's quantity (0 removes it) and reloads the cart.
    let set_qty = Callback::new(move |(pid, qty): (String, u32)| {
        let path = format!("/cart/{}", shop_id());
        error.set(None);
        spawn_local(async move {
            match api::put(&path, &json!({ "product_id": pid, "qty": qty })).await {
                Ok(()) => cart.refetch(),
                Err(e) if e.status == 401 => error.set(Some("Log in to add to your cart.".into())),
                Err(e) => error.set(Some(e.message)),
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
                    <h1>{s.shop.name.clone()}</h1>
                    <ShareShop id=s.shop.id.clone() name=s.shop.name.clone()/>
                    {move || error.get().map(|m| view! {
                        <p class="error" role="alert">{m} " " <a href="/login">"Log in"</a></p>
                    })}
                    {if s.products.is_empty() {
                        view! { <Notice>"This shop has nothing for sale yet."</Notice> }.into_any()
                    } else {
                        view! {
                            <ul class="grid">
                                {s.products.into_iter().map(|p| {
                                    let pid = p.id.clone();
                                    let pid2 = p.id.clone();
                                    let stock = p.stock;
                                    view! {
                                        <li class="card">
                                            <Photo key=p.images.first().cloned() alt=p.title.clone()/>
                                            <h3>{p.title}</h3>
                                            <p class="price">{money::rupees(p.price_paise)}</p>
                                            <p class="muted">{if stock > 0 { format!("{stock} in stock") } else { "Out of stock".into() }}</p>
                                            <button
                                                disabled={move || stock <= i64::from(in_cart(&pid)) || in_cart(&pid) >= 99}
                                                on:click=move |_| set_qty.run((pid2.clone(), in_cart(&pid2) + 1))>
                                                {let pid = p.id.clone(); move || match in_cart(&pid) {
                                                    0 => "Add to cart".to_owned(),
                                                    n => format!("Add one more ({n})"),
                                                }}
                                            </button>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any()
                    }}
                    <CartPanel shop=s.shop cart=cart set_qty=set_qty/>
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
) -> impl IntoView {
    let path = format!("/cart/{}/checkout", shop.id);
    let address = RwSignal::new(String::new());
    let home = RwSignal::new(None::<Point>);
    let checkout = Action::new_local(move |(): &()| {
        let path = path.clone();
        let (address, home) = (address.get_untracked(), home.get_untracked());
        async move {
            let Some(p) = home else {
                return Err(api::ApiError::local("Tap the map to show where you are."));
            };
            let body = json!({ "address": address, "lat": p.lat, "lon": p.lon });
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
            let _ = window().location().set_href(&next);
        }
    });

    view! {
        <div class="panel stack">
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
                        {c.lines.into_iter().map(|l| {
                            let (minus, plus) = (l.product_id.clone(), l.product_id.clone());
                            let qty = l.qty;
                            view! {
                                <li class="line">
                                    <span class="grow">{l.title} " × " {qty}</span>
                                    <span>{money::rupees(l.price_paise * i64::from(qty))}</span>
                                    <button class="secondary small" aria-label="One less"
                                        on:click=move |_| set_qty.run((minus.clone(), qty - 1))>"−"</button>
                                    <button class="secondary small" aria-label="One more"
                                        disabled={i64::from(qty) >= l.stock || qty >= 99}
                                        on:click=move |_| set_qty.run((plus.clone(), qty + 1))>"+"</button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                    <p class="muted">"Items " {money::rupees(c.subtotal_paise)} " + delivery " {money::rupees(c.delivery_paise)}</p>
                    <p class="price">"Total " {money::rupees(c.total_paise)}</p>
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
