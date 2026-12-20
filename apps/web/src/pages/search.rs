//! The home page: search, a banner, the aisles, and real products from each.

use std::time::Duration;

use leptos::{ev::SubmitEvent, html, prelude::*};

use super::{ErrorLine, Notice, OffTag, Photo, Price, friends::Picks};
use crate::{
    Session, api, art,
    icons::{Glyph, Icon},
};

/// An aisle on the home page: a search for its words, on its own colour.
struct Aisle {
    name: &'static str,
    query: &'static str,
    art: &'static str,
    tile: &'static str,
}

const AISLES: [Aisle; 8] = [
    Aisle {
        name: "Fruits",
        query: "fruits",
        art: art::FRUITS,
        tile: "#ffe7d6",
    },
    Aisle {
        name: "Vegetables",
        query: "vegetables",
        art: art::VEGETABLES,
        tile: "#ddf4e4",
    },
    Aisle {
        name: "Flowers",
        query: "flowers",
        art: art::FLOWERS,
        tile: "#ffe1ec",
    },
    Aisle {
        name: "Dairy",
        query: "milk curd paneer",
        art: art::DAIRY,
        tile: "#e3eeff",
    },
    Aisle {
        name: "Grains",
        query: "rice atta dal",
        art: art::GRAINS,
        tile: "#fff3c4",
    },
    Aisle {
        name: "Spices",
        query: "spices masala",
        art: art::SPICES,
        tile: "#ffe3de",
    },
    Aisle {
        name: "Bakery",
        query: "bread and cake",
        art: art::BAKERY,
        tile: "#f5e9da",
    },
    Aisle {
        name: "Home",
        query: "cleaning and home care",
        art: art::HOME,
        tile: "#ece7ff",
    },
];

/// The aisles that get a row of products on the home page, in this order.
const RAILS: [usize; 4] = [0, 1, 3, 2];

struct Slide {
    kicker: &'static str,
    big: &'static str,
    art: &'static str,
    tone: &'static str,
}

/// What the banner says. Facts about Mandi, never adverts: search and the
/// home page carry no paid placements.
const SLIDES: [Slide; 3] = [
    Slide {
        kicker: "From shops near you",
        big: "Fresh, local, and every rupee shown before you pay",
        art: art::SHOP,
        tone: "linear-gradient(135deg, #1e3a8a, #2563eb)",
    },
    Slide {
        kicker: "Friends' picks",
        big: "See the shops your friends order from",
        art: art::FRIENDS,
        tone: "linear-gradient(135deg, #312e81, #4f46e5)",
    },
    Slide {
        kicker: "Search your way",
        big: "Type “gulab”, “doodh” or “aloo”, even with a typo",
        art: art::SEARCH,
        tone: "linear-gradient(135deg, #0c4a6e, #0284c7)",
    },
];

const SLIDE_EVERY: Duration = Duration::from_secs(5);

fn search_url(q: &str) -> String {
    format!(
        "/search?q={}",
        String::from(js_sys::encode_uri_component(q))
    )
}

#[component]
pub fn SearchPage() -> impl IntoView {
    let session = expect_context::<Session>();
    let query = RwSignal::new(String::new());
    let search = Action::new_local(|q: &String| {
        let url = search_url(q);
        async move { api::get::<Vec<api::Hit>>(&url).await }
    });
    let run = move |q: String| {
        query.set(q.clone());
        search.dispatch(q);
    };
    let on_submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        if !query.with_untracked(|q| q.trim().is_empty()) {
            search.dispatch(query.get_untracked());
        }
    };
    // The part of the email before the @ is the only name Mandi knows.
    let hello = move || {
        session.me.with(|me| match me {
            Some(m) => format!("Namaste, {}", m.email.split('@').next().unwrap_or_default()),
            None => "Namaste".to_owned(),
        })
    };
    let searching = move || search.value().with(Option::is_some) || search.pending().get();

    view! {
        <section>
            <div class="homehead">
                <p>"Local shops, the whole bill up front"</p>
                <h1>{hello}</h1>
                <form class="searchbar" role="search" on:submit=on_submit>
                    <Glyph icon=Icon::Search/>
                    <input
                        type="search"
                        enterkeyhint="search"
                        aria-label="Search products"
                        placeholder="Search “gulab”, “aloo”, “doodh”…"
                        prop:value=move || query.get()
                        on:input=move |ev| query.set(event_target_value(&ev))
                    />
                </form>
            </div>
            <ul class="tiles" aria-label="Aisles">
                {AISLES.iter().enumerate().map(|(i, a)| {
                    let q = a.query;
                    view! {
                        <li class="rise" style=format!("animation-delay:{}ms", 40 * i)>
                            <button type="button" class="tile"
                                aria-pressed=move || (query.get() == q).to_string()
                                on:click=move |_| run(q.to_owned())>
                                <span class="face" style=format!("background:{}", a.tile)>
                                    <svg viewBox="0 0 64 64" aria-hidden="true" inner_html=a.art></svg>
                                </span>
                                {a.name}
                            </button>
                        </li>
                    }
                }).collect_view()}
            </ul>
            {move || if searching() {
                view! { <Results search=search/> }.into_any()
            } else {
                view! {
                    <Banner/>
                    <Picks/>
                    {RAILS.iter().map(|&i| {
                        let a = &AISLES[i];
                        view! { <Rail name=a.name query=a.query see_all=Callback::new(run)/> }
                    }).collect_view()}
                    <Notice>"Say what you need, in English, Hindi or Hinglish. Add a price if you like, such as “under ₹500”."</Notice>
                }.into_any()
            }}
        </section>
    }
}

#[component]
fn Results(search: Action<String, Result<Vec<api::Hit>, api::ApiError>>) -> impl IntoView {
    move || {
        if search.pending().get() {
            return view! { <Notice>"Searching…"</Notice> }.into_any();
        }
        match search.value().get() {
            None => ().into_any(),
            Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
            Some(Ok(hits)) if hits.is_empty() => {
                view! { <Notice>"Nothing matches that yet. Try another word."</Notice> }.into_any()
            }
            Some(Ok(hits)) => view! {
                {hits.iter().all(|h| !h.by_words).then(|| view! {
                    <Notice>"Nothing uses those words. These are the closest in meaning:"</Notice>
                })}
                <ul class="grid">
                    {hits.into_iter().enumerate().map(|(i, h)| view! {
                        <li class="rise" style=format!("animation-delay:{}ms", 30 * i.min(10))>
                            <HitCard hit=h/>
                        </li>
                    }).collect_view()}
                </ul>
            }
            .into_any(),
        }
    }
}

/// One product from search, as a card that opens its shop.
#[component]
fn HitCard(hit: api::Hit) -> impl IntoView {
    view! {
        <a class="card hit" href=format!("/store/{}", hit.shop_id)>
            <div class="pic">
                <Photo key=hit.image.clone() alt=hit.title.clone()/>
                <OffTag price=hit.price_paise mrp=hit.mrp_paise/>
            </div>
            <h3>{hit.title}</h3>
            <div class="foot">
                <Price price=hit.price_paise mrp=hit.mrp_paise/>
                <span class="go" aria-hidden="true"><Glyph icon=Icon::Arrow/></span>
            </div>
        </a>
    }
}

/// A sideways row of real products for one aisle, from search. While it
/// loads it shows grey cards; when it fails or finds nothing it isn't shown.
#[component]
fn Rail(name: &'static str, query: &'static str, see_all: Callback<String>) -> impl IntoView {
    let hits =
        LocalResource::new(
            move || async move { api::get::<Vec<api::Hit>>(&search_url(query)).await },
        );
    move || {
        match hits.get() {
        None => view! {
            <h2>{name}</h2>
            <ul class="rail products" aria-busy="true">
                {(0..3).map(|_| view! { <li><div class="card skeleton"></div></li> }).collect_view()}
            </ul>
        }
        .into_any(),
        // Search still works when one row can't load.
        Some(Err(_)) => ().into_any(),
        Some(Ok(list)) if list.is_empty() => ().into_any(),
        Some(Ok(list)) => view! {
            <div class="railhead">
                <h2>{name}</h2>
                <button type="button" class="link" on:click=move |_| see_all.run(query.to_owned())>
                    "See all"
                </button>
            </div>
            <ul class="rail products">
                {list.into_iter().take(10).map(|h| view! { <li><HitCard hit=h/></li> }).collect_view()}
            </ul>
        }
        .into_any(),
    }
    }
}

/// Three slides that swipe, and move on by themselves every few seconds until
/// the person touches them. With Reduce Motion on they stay put.
#[component]
fn Banner() -> impl IntoView {
    let strip = NodeRef::<html::Div>::new();
    let at = RwSignal::new(0usize);
    let touched = RwSignal::new(false);
    let still = window()
        .match_media("(prefers-reduced-motion: reduce)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches());
    let go = move |i: usize| {
        if let Some(el) = strip.get_untracked() {
            el.scroll_to_with_x_and_y(f64::from(el.client_width()) * i as f64, 0.0);
        }
    };
    if !still
        && let Ok(timer) = set_interval_with_handle(
            move || {
                if !touched.get_untracked() {
                    go((at.get_untracked() + 1) % SLIDES.len());
                }
            },
            SLIDE_EVERY,
        )
    {
        on_cleanup(move || timer.clear());
    }
    let on_scroll = move |_| {
        if let Some(el) = strip.get_untracked() {
            let width = f64::from(el.client_width().max(1));
            at.set((f64::from(el.scroll_left()) / width).round() as usize);
        }
    };

    view! {
        <div class="carousel rise" aria-roledescription="carousel" aria-label="About Mandi">
            <div class="strip" node_ref=strip on:scroll=on_scroll on:pointerdown=move |_| touched.set(true)>
                {SLIDES.iter().enumerate().map(|(i, s)| view! {
                    <div class="banner"
                        style=format!("background-image:radial-gradient(rgb(255 255 255 / .12) 1.4px, transparent 1.6px), {}", s.tone)
                        role="group" aria-roledescription="slide" aria-label=format!("{} of {}", i + 1, SLIDES.len())>
                        <div>
                            <p class="kicker">{s.kicker}</p>
                            <p class="big">{s.big}</p>
                        </div>
                        <svg class="art" viewBox="0 0 120 100" aria-hidden="true" inner_html=s.art></svg>
                    </div>
                }).collect_view()}
            </div>
            <div class="dots">
                {(0..SLIDES.len()).map(|i| view! {
                    <button type="button" class="dot" aria-label=format!("Show slide {}", i + 1)
                        aria-current=move || (at.get() == i).then_some("true")
                        on:click=move |_| { touched.set(true); go(i); }></button>
                }).collect_view()}
            </div>
        </div>
    }
}
