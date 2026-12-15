//! A shop's money side: what it is owed, and its orders to deliver or cancel.

use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use serde_json::{Value, json};

use super::{ErrorLine, Notice, orders::status_label};
use crate::{api, money};

#[component]
pub fn ShopOrders(shop_id: String) -> impl IntoView {
    let id = shop_id.clone();
    let ledger = LocalResource::new(move || {
        let id = id.clone();
        async move { api::get::<api::Balance>(&format!("/shops/{id}/ledger")).await }
    });
    let id = shop_id.clone();
    let orders = LocalResource::new(move || {
        let id = id.clone();
        async move { api::get::<Vec<api::Order>>(&format!("/shops/{id}/orders")).await }
    });
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let act = Callback::new(move |(path, body): (String, Value)| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            if let Err(e) = api::post::<_, api::Order>(&path, &body).await {
                error.set(Some(e.message));
            }
            orders.refetch();
            ledger.refetch();
            busy.set(false);
        });
    });

    view! {
        <div class="panel stack">
            <h2>"Money"</h2>
            {move || match ledger.get() {
                None => view! { <Notice>"Loading balance…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(b)) => view! {
                    <p>"Held for orders not yet delivered: " <strong>{money::rupees(b.pending)}</strong></p>
                    <p>"Earned from delivered orders: " <strong>{money::rupees(b.posted)}</strong></p>
                }.into_any(),
            }}
            <h2>"Orders"</h2>
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
            {move || match orders.get() {
                None => view! { <Notice>"Loading orders…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(list)) if list.is_empty() => view! { <Notice>"No orders yet."</Notice> }.into_any(),
                Some(Ok(list)) => view! {
                    <ul class="list">
                        {list.into_iter().map(|o| {
                            let paid = o.status == "paid";
                            let deliver = format!("/shops/{}/orders/{}/deliver", o.shop_id, o.id);
                            let cancel = format!("/shops/{}/orders/{}/cancel", o.shop_id, o.id);
                            let items: Vec<String> = o.lines.iter().map(|l| format!("{} × {}", l.title, l.qty)).collect();
                            let code = RwSignal::new(String::new());
                            let hand_over = move |ev: SubmitEvent| {
                                ev.prevent_default();
                                act.run((deliver.clone(), json!({ "code": code.get_untracked() })));
                            };
                            view! {
                                <li class="line wrap">
                                    <span class="grow">{items.join(", ")}</span>
                                    <span class="tag">{status_label(&o.status)}</span>
                                    <span>{money::rupees(o.total_paise)}</span>
                                    {paid.then(|| view! {
                                        <form class="row tight" on:submit=hand_over>
                                            <input inputmode="numeric" maxlength="4" placeholder="Customer's code"
                                                aria-label="Customer's delivery code"
                                                on:input=move |ev| code.set(event_target_value(&ev))/>
                                            <button type="submit" class="small" disabled=move || busy.get()>"Delivered it ourselves"</button>
                                        </form>
                                        <button class="danger small" disabled=move || busy.get()
                                            on:click=move |_| act.run((cancel.clone(), json!({})))>"Cancel and refund"</button>
                                    })}
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
        </div>
    }
}
