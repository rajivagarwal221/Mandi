//! For Mandi's admins: orders waiting for a decision, and flagged accounts.

use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use serde_json::json;

use super::{ErrorLine, Notice};
use crate::{api, money};

#[component]
pub fn HeldOrders() -> impl IntoView {
    let held = LocalResource::new(|| api::get::<Vec<api::Held>>("/admin/holds"));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let decide = Callback::new(move |path: String| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            if let Err(e) = api::act::<api::Order>(&path).await {
                error.set(Some(e.message));
            }
            held.refetch();
            busy.set(false);
        });
    });
    view! {
        <div class="panel stack">
            <h2>"Orders to check"</h2>
            <p class="muted">"These can't be paid for until you approve them. Undecided ones end after a day."</p>
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
            {move || match held.get() {
                None => view! { <Notice>"Loading…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(list)) if list.is_empty() => view! { <Notice>"Nothing to check."</Notice> }.into_any(),
                Some(Ok(list)) => view! {
                    <ul class="list">
                        {list.into_iter().map(|h| {
                            let approve = format!("/admin/holds/{}/approve", h.order_id);
                            let reject = format!("/admin/holds/{}/reject", h.order_id);
                            view! {
                                <li class="line wrap">
                                    <span class="grow">
                                        <strong>{money::rupees(h.total_paise)}</strong> " from " {h.shop_name} " by " {h.email}
                                        <br/>
                                        <span class="muted">{h.reason}</span>
                                    </span>
                                    <button class="small" disabled=move || busy.get()
                                        on:click=move |_| decide.run(approve.clone())>"Approve"</button>
                                    <button class="danger small" disabled=move || busy.get()
                                        on:click=move |_| decide.run(reject.clone())>"Reject"</button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
        </div>
    }
}

#[component]
pub fn Flags() -> impl IntoView {
    let flags = LocalResource::new(|| api::get::<Vec<api::Flag>>("/admin/flags"));
    let (email, reason) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let done = move |result: Result<(), api::ApiError>| {
        match result {
            Ok(()) => {
                email.set(String::new());
                reason.set(String::new());
            }
            Err(e) => error.set(Some(e.message)),
        }
        flags.refetch();
        busy.set(false);
    };
    let add = move |ev: SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        error.set(None);
        let body = json!({ "email": email.get_untracked(), "reason": reason.get_untracked() });
        spawn_local(async move { done(api::post_empty("/admin/flags", &body).await) });
    };
    let clear = move |id: String| {
        busy.set(true);
        error.set(None);
        spawn_local(async move { done(api::delete(&format!("/admin/flags/{id}")).await) });
    };
    view! {
        <div class="panel stack">
            <h2>"Flagged accounts"</h2>
            <p class="muted">"Their orders are always held. So are big orders from accounts that share an address, device or UPI id with them."</p>
            <form class="stack" on:submit=add>
                <label>"Email"
                    <input type="email" required prop:value=move || email.get()
                        on:input=move |ev| email.set(event_target_value(&ev))/>
                </label>
                <label>"Reason"
                    <input required maxlength="200" prop:value=move || reason.get()
                        on:input=move |ev| reason.set(event_target_value(&ev))/>
                </label>
                <button type="submit" disabled=move || busy.get()>"Flag account"</button>
            </form>
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
            {move || match flags.get() {
                None => view! { <Notice>"Loading…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(list)) if list.is_empty() => view! { <Notice>"No flagged accounts."</Notice> }.into_any(),
                Some(Ok(list)) => view! {
                    <ul class="list">
                        {list.into_iter().map(|f| view! {
                            <li class="line wrap">
                                <span class="grow">{f.email} <br/> <span class="muted">{f.reason}</span></span>
                                <button class="secondary small" disabled=move || busy.get()
                                    on:click=move |_| clear(f.user_id.clone())>"Remove flag"</button>
                            </li>
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
        </div>
    }
}
