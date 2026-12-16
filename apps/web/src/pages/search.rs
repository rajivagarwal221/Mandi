use leptos::{ev::SubmitEvent, prelude::*};

use super::{ErrorLine, Notice, Photo, friends::Picks};
use crate::{api, money};

#[component]
pub fn SearchPage() -> impl IntoView {
    let query = RwSignal::new(String::new());
    let search = Action::new_local(|q: &String| {
        let url = format!(
            "/search?q={}",
            String::from(js_sys::encode_uri_component(q))
        );
        async move { api::get::<Vec<api::Hit>>(&url).await }
    });
    let on_submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        search.dispatch(query.get_untracked());
    };

    view! {
        <section>
            <h1>"Find it nearby"</h1>
            <form class="row" role="search" on:submit=on_submit>
                <input
                    type="search"
                    aria-label="Search products"
                    placeholder="birthday gift under ₹500"
                    prop:value=move || query.get()
                    on:input=move |ev| query.set(event_target_value(&ev))
                />
                <button type="submit">"Search"</button>
            </form>
            {move || {
                if search.pending().get() {
                    return view! { <Notice>"Searching…"</Notice> }.into_any();
                }
                match search.value().get() {
                    None => view! { <Notice>"Say what you need, in English, Hindi or Hinglish. Add a price if you like, such as “under ₹500”."</Notice> <Picks/> }.into_any(),
                    Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                    Some(Ok(hits)) if hits.is_empty() => {
                        view! { <Notice>"Nothing matches that yet. Try another word."</Notice> }.into_any()
                    }
                    Some(Ok(hits)) => view! {
                        {hits.iter().all(|h| !h.by_words).then(|| view! {
                            <Notice>"Nothing uses those words. These are the closest in meaning:"</Notice>
                        })}
                        <ul class="grid">
                            {hits.into_iter().map(|h| view! {
                                <li class="card">
                                    <Photo key=h.image.clone() alt=h.title.clone()/>
                                    <h3>{h.title}</h3>
                                    <p class="price">{money::rupees(h.price_paise)}</p>
                                    <a class="button secondary" href=format!("/store/{}", h.shop_id)>"Open shop"</a>
                                </li>
                            }).collect_view()}
                        </ul>
                    }.into_any(),
                }
            }}
        </section>
    }
}
