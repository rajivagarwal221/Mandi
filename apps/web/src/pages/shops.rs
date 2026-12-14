use leptos::{ev::SubmitEvent, prelude::*};
use serde_json::json;

use super::{ErrorLine, Notice};
use crate::api;

#[component]
pub fn ShopsPage() -> impl IntoView {
    let shops = LocalResource::new(|| api::get::<Vec<api::Shop>>("/shops"));
    let name = RwSignal::new(String::new());
    let create = Action::new_local(|name: &String| {
        let body = json!({ "name": name });
        async move { api::post::<_, api::Shop>("/shops", &body).await }
    });
    Effect::new(move |_| {
        if let Some(Ok(_)) = create.value().get() {
            name.set(String::new());
            shops.refetch();
        }
    });
    let on_submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        create.dispatch(name.get_untracked());
    };

    view! {
        <section>
            <h1>"My shops"</h1>
            {move || match shops.get() {
                None => view! { <Notice>"Loading your shops…"</Notice> }.into_any(),
                Some(Err(e)) if e.status == 401 => view! {
                    <p class="notice">"Please " <a href="/login">"log in"</a> " to see your shops."</p>
                }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(list)) => view! {
                    {list.is_empty().then(|| view! { <Notice>"You have no shops yet. Create one below."</Notice> })}
                    <ul class="list">
                        {list.into_iter().map(|s| view! {
                            <li>
                                <a href=format!("/shops/{}", s.id)>{s.name}</a>
                                <span class="tag">{s.role}</span>
                            </li>
                        }).collect_view()}
                    </ul>
                    <form class="row" on:submit=on_submit>
                        <input aria-label="New shop name" placeholder="New shop name" required maxlength="80"
                            prop:value=move || name.get()
                            on:input=move |ev| name.set(event_target_value(&ev))/>
                        <button type="submit" disabled=move || create.pending().get()>"Create shop"</button>
                    </form>
                    {move || match create.value().get() {
                        Some(Err(e)) => Some(view! { <ErrorLine message=e.message/> }),
                        _ => None,
                    }}
                }.into_any(),
            }}
        </section>
    }
}
