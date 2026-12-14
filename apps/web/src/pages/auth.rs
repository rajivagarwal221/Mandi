use leptos::{ev::SubmitEvent, prelude::*};
use leptos_router::hooks::use_navigate;
use serde_json::json;

use super::ErrorLine;
use crate::{Session, api};

/// Log-in and sign-up share one form.
#[component]
pub fn AuthPage(signup: bool) -> impl IntoView {
    let session = expect_context::<Session>();
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let submit = Action::new_local(move |(email, password): &(String, String)| {
        let body = json!({ "email": email, "password": password });
        let path = if signup {
            "/auth/signup"
        } else {
            "/auth/login"
        };
        async move { api::post::<_, api::Me>(path, &body).await }
    });
    let navigate = use_navigate();
    Effect::new(move |_| {
        if let Some(Ok(me)) = submit.value().get() {
            session.me.set(Some(me));
            navigate("/shops", Default::default());
        }
    });
    let on_submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        submit.dispatch((email.get_untracked(), password.get_untracked()));
    };

    view! {
        <section class="narrow">
            <h1>{if signup { "Create your account" } else { "Log in" }}</h1>
            <form class="stack" on:submit=on_submit>
                <label>"Email"
                    <input type="email" autocomplete="email" required
                        prop:value=move || email.get()
                        on:input=move |ev| email.set(event_target_value(&ev))/>
                </label>
                <label>"Password"
                    <input type="password" required minlength="10"
                        autocomplete=if signup { "new-password" } else { "current-password" }
                        prop:value=move || password.get()
                        on:input=move |ev| password.set(event_target_value(&ev))/>
                </label>
                {signup.then(|| view! { <small>"At least 10 characters."</small> })}
                <button type="submit" disabled=move || submit.pending().get()>
                    {move || match (submit.pending().get(), signup) {
                        (true, _) => "Please wait…",
                        (false, true) => "Create account",
                        (false, false) => "Log in",
                    }}
                </button>
            </form>
            {move || match submit.value().get() {
                Some(Err(e)) => Some(view! { <ErrorLine message=e.message/> }),
                _ => None,
            }}
            <p>
                {if signup {
                    view! { "Already have an account? " <a href="/login">"Log in"</a> }.into_any()
                } else {
                    view! { "New here? " <a href="/signup">"Create an account"</a> }.into_any()
                }}
            </p>
        </section>
    }
}
