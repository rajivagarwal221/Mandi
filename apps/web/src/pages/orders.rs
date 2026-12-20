//! The customer's orders: what was bought, whether it's paid, and cancelling.

use leptos::{prelude::*, task::spawn_local};
use leptos_router::hooks::use_params_map;
use serde_json::json;

use super::{ErrorLine, Notice, track::Tracker};
use crate::{
    api, haptics,
    icons::{Glyph, Icon},
    money,
};

/// "awaiting_payment" → words a person reads.
pub fn status_label(status: &str) -> &'static str {
    match status {
        "awaiting_payment" => "Waiting for payment",
        "held" => "We're checking this order",
        "paid" => "Paid — the shop is preparing it",
        "out_for_delivery" => "On its way",
        "delivered" => "Delivered",
        "cancelled" => "Cancelled",
        "expired" => "Expired (not paid in 30 minutes)",
        _ => "Unknown",
    }
}

/// The colour of a status pill: waiting, moving, done or stopped.
fn tone(status: &str) -> &'static str {
    match status {
        "awaiting_payment" | "held" => "status wait",
        "paid" | "out_for_delivery" => "status moving",
        "delivered" => "status good",
        _ => "status off",
    }
}

/// How far along an order is, out of the four steps, or `None` for an order
/// that stopped.
fn step(status: &str) -> Option<usize> {
    match status {
        "awaiting_payment" | "held" => Some(0),
        "paid" => Some(1),
        "out_for_delivery" => Some(2),
        "delivered" => Some(3),
        _ => None,
    }
}

const STEPS: [&str; 4] = ["Placed", "Paid", "On the way", "Delivered"];

#[component]
pub fn OrdersPage() -> impl IntoView {
    let orders = LocalResource::new(|| api::get::<Vec<api::Order>>("/orders"));
    view! {
        <section>
            <h1>"My orders"</h1>
            {move || match orders.get() {
                None => view! { <Notice>"Loading orders…"</Notice> }.into_any(),
                Some(Err(e)) if e.status == 401 => view! {
                    <p class="notice">"Please " <a href="/login">"log in"</a> " to see your orders."</p>
                }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(list)) if list.is_empty() => {
                    view! { <Notice>"No orders yet. " <a href="/">"Find something to buy"</a></Notice> }.into_any()
                }
                Some(Ok(list)) => view! {
                    <ul class="cards">
                        {list.into_iter().enumerate().map(|(i, o)| view! {
                            <li class="rise" style=format!("animation-delay:{}ms", 30 * i.min(10))>
                                <a class="rowcard" href=format!("/orders/{}", o.id)>
                                    <span class="badge"><Glyph icon=Icon::Bag/></span>
                                    <span class="grow">
                                        <strong>
                                            {o.lines.first().map(|l| l.title.clone()).unwrap_or_default()}
                                            {(o.lines.len() > 1).then(|| format!(" + {} more", o.lines.len() - 1))}
                                        </strong>
                                        <span class=tone(&o.status)>{status_label(&o.status)}</span>
                                    </span>
                                    <span class="amount">{money::rupees(o.total_paise)}</span>
                                </a>
                            </li>
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
        </section>
    }
}

#[component]
pub fn OrderPage() -> impl IntoView {
    let params = use_params_map();
    let oid = move || params.read().get("oid").unwrap_or_default();
    let order = LocalResource::new(move || {
        let id = oid();
        async move { api::get::<api::Order>(&format!("/orders/{id}")).await }
    });
    let moved = Callback::new(move |()| order.refetch());
    let cancel = Action::new_local(move |(): &()| {
        let path = format!("/orders/{}/cancel", oid());
        async move { api::act::<api::Order>(&path).await }
    });
    Effect::new(move |_| {
        if cancel.value().get().is_some() {
            order.refetch();
        }
    });

    view! {
        <section>
            {move || match order.get() {
                None => view! { <Notice>"Loading order…"</Notice> }.into_any(),
                Some(Err(e)) if e.status == 401 => view! {
                    <p class="notice">"Please " <a href="/login">"log in"</a> " to see this order."</p>
                }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(o)) => {
                    let can_cancel = matches!(o.status.as_str(), "held" | "awaiting_payment" | "paid");
                    let refund_note = o.status == "paid";
                    let tracked = matches!(o.status.as_str(), "paid" | "out_for_delivery" | "delivered");
                    let paid = tracked;
                    view! {
                        <div class="sheet rise">
                            <p class="muted">"Order " {o.id.chars().take(8).collect::<String>()}</p>
                            <h1>{status_label(&o.status)}</h1>
                            {step(&o.status).map(|at| view! {
                                <ol class="steps" aria-label="Progress">
                                    {STEPS.iter().enumerate().map(|(i, name)| view! {
                                        <li class:reached=i <= at aria-current=(i == at).then_some("step")>{*name}</li>
                                    }).collect_view()}
                                </ol>
                            })}
                        </div>
                        {(o.status == "held").then(|| view! {
                            <p class="muted">"Some orders get a quick look before payment. You haven't been charged. Come back here to pay once it's approved, usually within a day."</p>
                        })}
                        {o.drop_off.as_ref().map(|d| view! {
                            <p class="muted">"To " {d.address.clone()}</p>
                        })}
                        {(o.drop_off.is_some() && tracked).then(|| view! {
                            <Tracker order_id=o.id.clone() status=o.status.clone() moved=moved/>
                        })}
                        <div class="panel">
                            <h2>"What you ordered"</h2>
                            <ul class="list">
                                {o.lines.into_iter().map(|l| view! {
                                    <li class="line">
                                        <span class="grow">{l.title} " × " {l.qty}</span>
                                        <span>{money::rupees(l.price_paise * l.qty)}</span>
                                    </li>
                                }).collect_view()}
                            </ul>
                            <dl class="bill">
                                <dt>"Items"</dt><dd>{money::rupees(o.subtotal_paise)}</dd>
                                <dt>"Delivery"</dt><dd>{money::rupees(o.delivery_paise)}</dd>
                                {(o.discount_paise > 0).then(|| view! {
                                    <dt class="save">{format!("Coupon {}, paid by Mandi", o.coupon_code.clone().unwrap_or_default())}</dt>
                                    <dd class="save">{format!("−{}", money::rupees(o.discount_paise))}</dd>
                                })}
                                {(o.total_paise != o.subtotal_paise + o.delivery_paise - o.discount_paise).then(|| view! {
                                    <dt>"Other fees"</dt><dd>{money::rupees(o.total_paise - o.subtotal_paise - o.delivery_paise + o.discount_paise)}</dd>
                                })}
                                <dt class="total">{if paid { "You paid" } else { "You pay" }}</dt>
                                <dd class="total">{money::rupees(o.total_paise)}</dd>
                            </dl>
                        </div>
                        <div class="row">
                            {(o.status == "awaiting_payment").then(|| o.payment_url.clone()).flatten().map(|url| view! {
                                <a class="button" href=url>"Pay now"</a>
                            })}
                            {can_cancel.then(|| view! {
                                <button class="danger" disabled=move || cancel.pending().get()
                                    on:click=move |_| { cancel.dispatch(()); }>
                                    {if refund_note { "Cancel and refund" } else { "Cancel order" }}
                                </button>
                            })}
                        </div>
                        {(o.status == "delivered").then(|| view! { <Rate order_id=o.id.clone()/> })}
                        <p><a class="button secondary" href=format!("/store/{}", o.shop_id)>"Back to the shop"</a></p>
                    }.into_any()
                }
            }}
            {move || match cancel.value().get() {
                Some(Err(e)) => Some(view! { <ErrorLine message=e.message/> }),
                _ => None,
            }}
        </section>
    }
}

#[derive(Clone, serde::Deserialize)]
struct Stars {
    stars: Option<i16>,
}

/// 1 to 5 stars for the shop, once the order has arrived. Tapping again
/// changes them.
#[component]
fn Rate(order_id: String) -> impl IntoView {
    let path = format!("/orders/{order_id}/rating");
    let given = RwSignal::new(None::<i16>);
    let error = RwSignal::new(None::<String>);
    let saved = RwSignal::new(false);
    {
        let path = path.clone();
        spawn_local(async move {
            // Unknown stays unset; they can still rate.
            if let Ok(s) = api::get::<Stars>(&path).await {
                given.set(s.stars);
            }
        });
    }
    let pick = move |n: i16| {
        let path = path.clone();
        let before = given.get_untracked();
        given.set(Some(n));
        error.set(None);
        saved.set(false);
        spawn_local(async move {
            match api::put(&path, &json!({ "stars": n })).await {
                Ok(()) => {
                    haptics::done();
                    saved.set(true);
                }
                Err(e) => {
                    haptics::stop();
                    given.set(before);
                    error.set(Some(e.message));
                }
            }
        });
    };
    view! {
        <div class="panel stack">
            <h2>"How was the shop?"</h2>
            <div class="starrow" role="radiogroup" aria-label="Rate the shop">
                {(1..=5).map(|n: i16| {
                    let pick = pick.clone();
                    view! {
                        <button type="button" role="radio" class="star"
                            class:lit=move || given.get().is_some_and(|g| g >= n)
                            aria-checked=move || (given.get() == Some(n)).to_string()
                            aria-label=format!("{n} star{}", if n == 1 { "" } else { "s" })
                            on:click=move |_| pick(n)>"★"</button>
                    }
                }).collect_view()}
            </div>
            <p class="muted">"Only people whose order arrived can rate. Other customers see the average."</p>
            {move || saved.get().then(|| view! { <p class="done" role="status">"Thanks, your rating is saved."</p> })}
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
        </div>
    }
}
