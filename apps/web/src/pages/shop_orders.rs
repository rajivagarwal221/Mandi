//! A shop's money side: what it is owed, and its orders to deliver or cancel.

use leptos::{prelude::*, task::spawn_local};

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
    let act = Callback::new(move |path: String| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            if let Err(e) = api::act::<api::Order>(&path).await {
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
                            view! {
                                <li class="line wrap">
                                    <span class="grow">{items.join(", ")}</span>
                                    <span class="tag">{status_label(&o.status)}</span>
                                    <span>{money::rupees(o.total_paise)}</span>
                                    {paid.then(|| view! {
                                        <button class="small" disabled=move || busy.get()
                                            on:click=move |_| act.run(deliver.clone())>"Mark delivered"</button>
                                        <button class="danger small" disabled=move || busy.get()
                                            on:click=move |_| act.run(cancel.clone())>"Cancel and refund"</button>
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
