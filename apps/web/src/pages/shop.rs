use leptos::{ev::SubmitEvent, html, prelude::*, task::spawn_local};
use leptos_router::hooks::use_params_map;
use serde_json::json;

use super::{
    ErrorLine, Notice, Photo, Price,
    counter::CounterSales,
    insight::{LateOrders, Sales},
    shop_orders::ShopOrders,
};
use crate::{
    api,
    map::{Area, Map, Pin, Point, Scene},
    money,
};

const MAX_PHOTO_BYTES: f64 = 5.0 * 1024.0 * 1024.0;

#[component]
pub fn ShopPage() -> impl IntoView {
    let params = use_params_map();
    let shop_id = move || params.read().get("id").unwrap_or_default();
    let shop = LocalResource::new(move || {
        let id = shop_id();
        async move { api::get::<api::Shop>(&format!("/shops/{id}")).await }
    });
    let products = LocalResource::new(move || {
        let id = shop_id();
        async move { api::get::<Vec<api::Product>>(&format!("/shops/{id}/products")).await }
    });
    // What's on the shelf, from the shop's public page.
    let stock = LocalResource::new(move || {
        let id = shop_id();
        async move { api::get::<api::Store>(&format!("/shops/{id}/catalog")).await }
    });
    let stock_of = move |pid: &str| -> Option<i64> {
        stock
            .get()?
            .ok()?
            .products
            .into_iter()
            .find(|p| p.id == pid)
            .map(|p| p.stock)
    };
    let changed = Callback::new(move |()| {
        products.refetch();
        stock.refetch();
    });

    view! {
        <section>
            {move || match shop.get() {
                None => view! { <Notice>"Loading shop…"</Notice> }.into_any(),
                Some(Err(e)) if e.status == 401 => view! {
                    <p class="notice">"Please " <a href="/login">"log in"</a> " to manage this shop."</p>
                }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(s)) => {
                    let can_edit = s.role != "staff";
                    view! {
                    <h1>{s.name}</h1>
                    <p class="muted">"Your role: " {s.role} " · " <a href=format!("/store/{}", shop_id())>"Open the shop page customers see"</a></p>
                    <LateOrders shop_id=shop_id()/>
                    <ShopOrders shop_id=shop_id()/>
                    <CounterSales shop_id=shop_id()/>
                    <Sales shop_id=shop_id()/>
                    {can_edit.then(|| view! { <Location shop_id=shop_id() store=stock/> })}
                    <AddProduct shop_id=shop_id() changed=changed/>
                    <h2>"Products"</h2>
                    {move || match products.get() {
                        None => view! { <Notice>"Loading products…"</Notice> }.into_any(),
                        Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                        Some(Ok(list)) if list.is_empty() => {
                            view! { <Notice>"No products yet. Add your first one above."</Notice> }.into_any()
                        }
                        Some(Ok(list)) => view! {
                            <ul class="grid">
                                {list.into_iter().map(|p| {
                                    let pid = p.id.clone();
                                    view! {
                                        <ProductCard shop_id=shop_id() product=p changed=changed
                                            stock=Signal::derive(move || stock_of(&pid))/>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any(),
                    }}
                }.into_any()}
            }}
        </section>
    }
}

#[component]
fn AddProduct(shop_id: String, changed: Callback<()>) -> impl IntoView {
    let title = RwSignal::new(String::new());
    let price = RwSignal::new(String::new());
    let mrp = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let path = format!("/shops/{shop_id}/products");
    let add = Action::new_local(move |(t, p, m, d): &(String, String, String, String)| {
        let (path, t, p, m, d) = (path.clone(), t.clone(), p.clone(), m.clone(), d.clone());
        async move {
            let Some(paise) = money::parse_rupees(&p) else {
                return Err(api::ApiError::local("Enter a price like 450 or 450.50."));
            };
            let mrp_paise = match m.trim() {
                "" => None,
                m => match money::parse_rupees(m) {
                    Some(v) => Some(v),
                    None => {
                        return Err(api::ApiError::local(
                            "Enter the MRP like 500, or leave it empty.",
                        ));
                    }
                },
            };
            let body = json!({ "title": t, "price_paise": paise, "mrp_paise": mrp_paise, "description": d });
            api::post::<_, api::Product>(&path, &body).await
        }
    });
    Effect::new(move |_| {
        if let Some(Ok(_)) = add.value().get() {
            title.set(String::new());
            price.set(String::new());
            mrp.set(String::new());
            description.set(String::new());
            changed.run(());
        }
    });
    let on_submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        add.dispatch((
            title.get_untracked(),
            price.get_untracked(),
            mrp.get_untracked(),
            description.get_untracked(),
        ));
    };

    view! {
        <form class="stack panel" on:submit=on_submit>
            <h2>"Add a product"</h2>
            <label>"Name"
                <input required maxlength="120" placeholder="Red roses (12 stems)"
                    prop:value=move || title.get()
                    on:input=move |ev| title.set(event_target_value(&ev))/>
            </label>
            <label>"Price (₹)"
                <input required inputmode="decimal" placeholder="450"
                    prop:value=move || price.get()
                    on:input=move |ev| price.set(event_target_value(&ev))/>
            </label>
            <label>"MRP (₹), if printed on the pack"
                <input inputmode="decimal" placeholder="500"
                    prop:value=move || mrp.get()
                    on:input=move |ev| mrp.set(event_target_value(&ev))/>
                <span class="muted">"Customers see it struck through, with the % off. It has to be more than your price."</span>
            </label>
            <label>"Description"
                <textarea maxlength="2000" rows="3"
                    prop:value=move || description.get()
                    on:input=move |ev| description.set(event_target_value(&ev))></textarea>
            </label>
            <button type="submit" disabled=move || add.pending().get()>
                {move || if add.pending().get() { "Adding…" } else { "Add product" }}
            </button>
            {move || match add.value().get() {
                Some(Err(e)) => Some(view! { <ErrorLine message=e.message/> }),
                _ => None,
            }}
        </form>
    }
}

#[component]
fn ProductCard(
    shop_id: String,
    product: api::Product,
    changed: Callback<()>,
    stock: Signal<Option<i64>>,
) -> impl IntoView {
    let file_input = NodeRef::<html::Input>::new();
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let base = format!("/shops/{shop_id}/products/{}", product.id);
    let photos = product.images.len();

    let upload_path = format!("{base}/images");
    let on_file = move |_| {
        let Some(input) = file_input.get() else {
            return;
        };
        let Some(file) = input.files().and_then(|f| f.get(0)) else {
            return;
        };
        if file.size() > MAX_PHOTO_BYTES {
            error.set(Some("Photos must be 5 MB or smaller.".to_owned()));
            input.set_value("");
            return;
        }
        let path = upload_path.clone();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::upload::<api::Product>(&path, file).await {
                Ok(_) => changed.run(()),
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
            input.set_value("");
        });
    };
    let mrp_input = RwSignal::new(String::new());
    let mrp_path = base.clone();
    // Empty removes the MRP; the API takes 0 for that.
    let on_mrp = move |ev: SubmitEvent| {
        ev.prevent_default();
        let raw = mrp_input.get_untracked();
        let paise = match raw.trim() {
            "" => 0,
            m => match money::parse_rupees(m) {
                Some(v) => v,
                None => {
                    error.set(Some(
                        "Enter the MRP like 500, or leave it empty to remove it.".to_owned(),
                    ));
                    return;
                }
            },
        };
        let path = mrp_path.clone();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::patch::<_, api::Product>(&path, &json!({ "mrp_paise": paise })).await {
                Ok(_) => {
                    mrp_input.set(String::new());
                    changed.run(());
                }
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
        });
    };
    let stock_input = RwSignal::new(String::new());
    let stock_path = format!("/shops/{shop_id}/stock/{}", product.id);
    let on_stock = move |ev: SubmitEvent| {
        ev.prevent_default();
        let Ok(qty) = stock_input.get_untracked().trim().parse::<i64>() else {
            error.set(Some("Enter how many you have, like 10.".to_owned()));
            return;
        };
        let path = stock_path.clone();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::put(&path, &json!({ "qty": qty })).await {
                Ok(()) => {
                    stock_input.set(String::new());
                    changed.run(());
                }
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
        });
    };
    let on_delete = move |_| {
        let path = base.clone();
        busy.set(true);
        spawn_local(async move {
            match api::delete(&path).await {
                Ok(()) => changed.run(()),
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
        });
    };

    view! {
        <li class="card">
            <Photo key=product.images.first().cloned() alt=product.title.clone()/>
            <h3>{product.title.clone()}</h3>
            <Price price=product.price_paise mrp=product.mrp_paise/>
            <form class="row tight" on:submit=on_mrp>
                <input inputmode="decimal" aria-label="MRP in rupees, empty to remove"
                    placeholder=if product.mrp_paise.is_some() { "New MRP" } else { "MRP" }
                    prop:value=move || mrp_input.get()
                    on:input=move |ev| mrp_input.set(event_target_value(&ev))/>
                <button type="submit" class="secondary small" disabled=move || busy.get()>"Set"</button>
            </form>
            <p class="muted">{format!("{photos} of 5 photos")} " · "
                {move || match stock.get() {
                    Some(n) => format!("{n} in stock"),
                    None => "stock …".to_owned(),
                }}
            </p>
            <form class="row tight" on:submit=on_stock>
                <input inputmode="numeric" placeholder="Stock" aria-label="Units in stock"
                    prop:value=move || stock_input.get()
                    on:input=move |ev| stock_input.set(event_target_value(&ev))/>
                <button type="submit" class="secondary small" disabled=move || busy.get()>"Set"</button>
            </form>
            <label class="button secondary" class:disabled={move || busy.get() || photos >= 5}>
                {move || if busy.get() { "Working…" } else { "Add photo" }}
                <input type="file" class="visually-hidden" accept="image/jpeg,image/png,image/webp"
                    node_ref=file_input on:change=on_file disabled={move || busy.get() || photos >= 5} />
            </label>
            <button class="danger" on:click=on_delete disabled=move || busy.get()>"Delete"</button>
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
        </li>
    }
}

/// Owners and managers say where riders collect orders.
#[component]
fn Location(
    shop_id: String,
    store: LocalResource<Result<api::Store, api::ApiError>>,
) -> impl IntoView {
    let zones = LocalResource::new(|| api::get::<Vec<Area>>("/zones"));
    let error = RwSignal::new(None::<String>);
    let saved = move || {
        store
            .get()
            .and_then(|s| s.ok())
            .and_then(|s| s.shop.location)
    };
    let scene = Memo::new(move |_| Scene {
        zones: zones.get().and_then(|z| z.ok()).unwrap_or_default(),
        route: Vec::new(),
        pins: saved().map(|p| (Pin::Shop, p)).into_iter().collect(),
    });
    let path = StoredValue::new(format!("/shops/{shop_id}/location"));
    let pick = Callback::new(move |p: Point| {
        error.set(None);
        spawn_local(async move {
            match api::put(&path.get_value(), &p).await {
                Ok(()) => store.refetch(),
                Err(e) => error.set(Some(e.message)),
            }
        });
    });

    view! {
        <div class="panel stack">
            <h2>"Shop location"</h2>
            {move || match zones.get() {
                None => view! { <Notice>"Loading map…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(z)) if z.is_empty() => {
                    view! { <Notice>"Mandi has no delivery areas yet. Ask a Mandi admin to add one."</Notice> }.into_any()
                }
                Some(Ok(_)) => view! {
                    <p class="muted">
                        {move || if saved().is_some() {
                            "Riders collect orders here. Tap the map to move it."
                        } else {
                            "Tap the map where your shop is. You can't take orders until you do."
                        }}
                    </p>
                    <Map scene=scene label="Delivery areas. Tap to set the shop's location." on_pick=pick/>
                }.into_any(),
            }}
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
        </div>
    }
}
