//! The customer's orders: what was bought, whether it's paid, and cancelling.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;

use super::{ErrorLine, Notice, track::Tracker};
use crate::{api, money};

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
                    <ul class="list">
                        {list.into_iter().map(|o| view! {
                            <li class="line">
                                <a class="grow" href=format!("/orders/{}", o.id)>
                                    {o.lines.first().map(|l| l.title.clone()).unwrap_or_default()}
                                    {(o.lines.len() > 1).then(|| format!(" + {} more", o.lines.len() - 1))}
                                </a>
                                <span class="tag">{status_label(&o.status)}</span>
                                <span>{money::rupees(o.total_paise)}</span>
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
                    view! {
                        <h1>"Order " {o.id.chars().take(8).collect::<String>()}</h1>
                        <p class="price">{status_label(&o.status)}</p>
                        {(o.status == "held").then(|| view! {
                            <p class="muted">"Some orders get a quick look before payment. You haven't been charged. Come back here to pay once it's approved, usually within a day."</p>
                        })}
                        {o.drop_off.as_ref().map(|d| view! {
                            <p class="muted">"To " {d.address.clone()}</p>
                        })}
                        {(o.drop_off.is_some() && tracked).then(|| view! {
                            <Tracker order_id=o.id.clone() status=o.status.clone() moved=moved/>
                        })}
                        <ul class="list">
                            {o.lines.into_iter().map(|l| view! {
                                <li class="line">
                                    <span class="grow">{l.title} " × " {l.qty}</span>
                                    <span>{money::rupees(l.price_paise * l.qty)}</span>
                                </li>
                            }).collect_view()}
                        </ul>
                        <p class="muted">"Items " {money::rupees(o.subtotal_paise)} " + delivery " {money::rupees(o.delivery_paise)}</p>
                        <p class="price">"Total " {money::rupees(o.total_paise)}</p>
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
                        <p><a href=format!("/store/{}", o.shop_id)>"Back to the shop"</a></p>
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
