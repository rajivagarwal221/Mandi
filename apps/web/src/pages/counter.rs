//! What a shop sold at its counter, as sent by the counter app.

use leptos::prelude::*;

use super::{ErrorLine, Notice, inbox::ago};
use crate::{api, money};

#[component]
pub fn CounterSales(shop_id: String) -> impl IntoView {
    let counter = LocalResource::new(move || {
        let path = format!("/shops/{shop_id}/pos/sales");
        async move { api::get::<api::Counter>(&path).await }
    });
    view! {
        <div class="panel stack">
            <h2>"Counter sales"</h2>
            {move || match counter.get() {
                None => view! { <Notice>"Loading counter sales…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(c)) if c.latest.is_empty() => view! {
                    <Notice>"Nothing sold at the counter yet. Sales made in the Mandi Counter app show up here."</Notice>
                }.into_any(),
                Some(Ok(c)) => view! {
                    <p>"Today: " <strong>{money::rupees(c.today.cash_paise + c.today.upi_paise)}</strong>
                        {format!(" from {} sales · {} in cash · {} by UPI", c.today.sales,
                            money::rupees(c.today.cash_paise), money::rupees(c.today.upi_paise))}</p>
                    <p class="muted">"This money went straight to the shop, so it isn't in the balance above. Counters that are offline send theirs later."</p>
                    <ul class="list">
                        {c.latest.into_iter().map(|s| view! {
                            <li class="line wrap">
                                <span class="grow">{s.items}
                                    {s.short.map(|names| view! {
                                        <span class="muted">{format!(" · sold more than Mandi knew of: {names}")}</span>
                                    })}
                                </span>
                                <span class="tag">{if s.paid_by == "upi" { "UPI" } else { "Cash" }}</span>
                                <span>{money::rupees(s.total_paise)}</span>
                                <span class="muted">{ago(&s.sold_at)}</span>
                            </li>
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
        </div>
    }
}
