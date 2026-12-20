//! Mandi web app (Leptos, client-side rendered). Served by the API on the
//! same origin, so the session cookie just works (design §8).

mod api;
mod art;
mod haptics;
mod icons;
mod native;
mod pages;

use leptos::{prelude::*, task::spawn_local};
use leptos_router::{
    components::{A, Route, Router, Routes},
    hooks::use_navigate,
    path,
};

use icons::{Glyph, Icon};
use ui::{map, money};

/// Who is logged in, shared with every page.
#[derive(Clone, Copy)]
pub struct Session {
    pub me: RwSignal<Option<api::Me>>,
    /// Notices that came since the inbox was last opened.
    pub unread: RwSignal<usize>,
}

fn main() {
    console_error_panic_hook::set_once();
    haptics::on_every_press();
    leptos::mount::mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    let session = Session {
        me: RwSignal::new(None),
        unread: RwSignal::new(0),
    };
    provide_context(session);
    spawn_local(async move {
        if let Ok(me) = api::get::<api::Me>("/me").await {
            session.me.set(Some(me));
        }
    });

    view! {
        <Router>
            <header class="top">
                <a href="/" class="brand"><span class="dot" aria-hidden="true"></span>"Mandi"</a>
                <nav aria-label="Account"><Account/></nav>
            </header>
            <nav class="tabbar" aria-label="Pages">
                <A href="/" exact=true><span class="pill"><Glyph icon=Icon::Home/></span>"Home"</A>
                <A href="/orders"><span class="pill"><Glyph icon=Icon::Bag/></span>"Orders"</A>
                <pages::inbox::InboxLink/>
                <A href="/friends"><span class="pill"><Glyph icon=Icon::Friends/></span>"Friends"</A>
                <A href="/shops"><span class="pill"><Glyph icon=Icon::Store/></span>"My shops"</A>
            </nav>
            <main>
                <Routes fallback=|| view! { <p class="notice">"Page not found. " <a href="/">"Go home"</a></p> }>
                    <Route path=path!("/") view=pages::search::SearchPage/>
                    <Route path=path!("/login") view=|| view! { <pages::auth::AuthPage signup=false/> }/>
                    <Route path=path!("/signup") view=|| view! { <pages::auth::AuthPage signup=true/> }/>
                    <Route path=path!("/shops") view=pages::shops::ShopsPage/>
                    <Route path=path!("/shops/:id") view=pages::shop::ShopPage/>
                    <Route path=path!("/store/:id") view=pages::store::StorePage/>
                    <Route path=path!("/admin") view=pages::insight::AdminPage/>
                    <Route path=path!("/inbox") view=pages::inbox::InboxPage/>
                    <Route path=path!("/friends") view=pages::friends::FriendsPage/>
                    <Route path=path!("/orders") view=pages::orders::OrdersPage/>
                    <Route path=path!("/orders/:oid") view=pages::orders::OrderPage/>
                </Routes>
            </main>
        </Router>
    }
}

/// "Log in", or "Log out" for whoever is signed in.
#[component]
fn Account() -> impl IntoView {
    let session = expect_context::<Session>();
    let navigate = use_navigate();
    let log_out = move |_| {
        let navigate = navigate.clone();
        spawn_local(async move {
            if api::logout().await.is_ok() {
                session.me.set(None);
                navigate("/", Default::default());
            }
        });
    };
    move || match session.me.get() {
        Some(_) => {
            view! { <button class="link" on:click=log_out.clone()>"Log out"</button> }.into_any()
        }
        None => view! { <a href="/login">"Log in"</a> }.into_any(),
    }
}
