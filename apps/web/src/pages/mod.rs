pub mod auth;
pub mod counter;
pub mod friends;
pub mod holds;
pub mod inbox;
pub mod insight;
pub mod orders;
pub mod search;
pub mod shop;
pub mod shop_orders;
pub mod shops;
pub mod store;
pub mod track;

use leptos::prelude::*;

/// A product photo, or a grey placeholder when there is none.
#[component]
pub fn Photo(key: Option<String>, alt: String) -> impl IntoView {
    match key {
        Some(k) => view! { <img class="photo" src=format!("/images/{k}") alt=alt loading="lazy"/> }
            .into_any(),
        None => {
            view! { <div class="photo placeholder" aria-hidden="true">"No photo"</div> }.into_any()
        }
    }
}

/// Grey status line used for loading and empty states.
#[component]
pub fn Notice(children: Children) -> impl IntoView {
    view! { <p class="notice">{children()}</p> }
}

/// Red line for errors, announced to screen readers.
#[component]
pub fn ErrorLine(message: String) -> impl IntoView {
    view! { <p class="error" role="alert">{message}</p> }
}
