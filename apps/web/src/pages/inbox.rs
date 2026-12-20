//! The inbox: what happened to your orders, your shops and your friendships,
//! and where friends who share have ordered.

use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};
use leptos_router::{components::A, hooks::use_location};
use serde::de::DeserializeOwned;
use serde_json::json;

use super::{Avatar, ErrorLine, Notice};
use crate::{
    Session, api,
    icons::{Glyph, Icon},
};

const REFRESH: Duration = Duration::from_secs(30);

/// The Inbox link in the menu, with how many notices are new.
#[component]
pub fn InboxLink() -> impl IntoView {
    let session = expect_context::<Session>();
    let check = move || {
        if session.me.get_untracked().is_none() {
            session.unread.set(0);
            return;
        }
        spawn_local(async move {
            // Without an answer the last number stays; the page says why.
            if let Ok(u) = api::get::<api::Unread>("/inbox/unread").await {
                session.unread.set(u.count);
            }
        });
    };
    let path = use_location().pathname;
    Effect::new(move || {
        session.me.track();
        path.track();
        check();
    });
    if let Ok(timer) = set_interval_with_handle(check, REFRESH) {
        on_cleanup(move || timer.clear());
    }
    view! {
        <A href="/inbox"><span class="pill"><Glyph icon=Icon::Bell/></span>"Inbox"
            {move || badge(session.unread.get()).map(|n| view! {
                <span class="count">{n}<span class="visually-hidden">" new"</span></span>
            })}
        </A>
    }
}

fn badge(unread: usize) -> Option<String> {
    match unread {
        0 => None,
        1..=99 => Some(unread.to_string()),
        _ => Some("99+".to_owned()),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Mine,
    Friends,
}

#[component]
pub fn InboxPage() -> impl IntoView {
    let tab = RwSignal::new(Tab::Mine);
    let button = move |this: Tab, name: &'static str| {
        view! {
            <button type="button" aria-pressed=move || (tab.get() == this).to_string()
                on:click=move |_| tab.set(this)>{name}</button>
        }
    };
    view! {
        <section>
            <h1>"Inbox"</h1>
            <div class="seg" role="group" aria-label="Show">{button(Tab::Mine, "For you")}{button(Tab::Friends, "Friends' orders")}</div>
            {move || match tab.get() {
                Tab::Mine => view! { <Mine/> }.into_any(),
                Tab::Friends => view! { <Friends/> }.into_any(),
            }}
        </section>
    }
}

/// A list that grows when asked for older entries.
struct Pages<T: Send + Sync + 'static> {
    path: &'static str,
    /// `None` until the first answer.
    items: RwSignal<Option<Vec<T>>>,
    next: RwSignal<Option<String>>,
    busy: RwSignal<bool>,
    error: RwSignal<Option<api::ApiError>>,
}

impl<T: Send + Sync + 'static> Clone for Pages<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Send + Sync + 'static> Copy for Pages<T> {}

impl<T: Clone + DeserializeOwned + Send + Sync + 'static> Pages<T> {
    /// `then` gets the first page, once it has come.
    fn new(path: &'static str, then: impl Fn(&[T]) + 'static) -> Self {
        let pages = Pages {
            path,
            items: RwSignal::new(None),
            next: RwSignal::new(None),
            busy: RwSignal::new(false),
            error: RwSignal::new(None),
        };
        pages.load(then);
        pages
    }

    fn load(self, then: impl Fn(&[T]) + 'static) {
        let path = match self.next.get_untracked() {
            Some(next) => format!("{}?before={next}", self.path),
            None => self.path.to_owned(),
        };
        self.busy.set(true);
        self.error.set(None);
        spawn_local(async move {
            let got = api::get::<api::Page<T>>(&path).await;
            // The person may have left this page meanwhile.
            if self.busy.try_set(false).is_some() {
                return;
            }
            match got {
                Ok(page) => {
                    then(&page.items);
                    self.next.set(page.next);
                    self.items
                        .update(|all| all.get_or_insert_default().extend(page.items));
                }
                Err(e) => self.error.set(Some(e)),
            }
        });
    }
}

#[component]
fn Mine() -> impl IntoView {
    let session = expect_context::<Session>();
    let pages = Pages::<api::Told>::new("/inbox", move |first| {
        let Some(newest) = first.first().filter(|n| n.new) else {
            return;
        };
        let body = json!({ "up_to": newest.at });
        spawn_local(async move {
            // If this fails they simply stay new until next time.
            if api::post_empty("/inbox/seen", &body).await.is_ok() {
                session.unread.set(0);
            }
        });
    });
    list(
        pages,
        "Nothing yet. News about your orders, shops and friends shows up here.",
        |n| {
            view! {
                <li>
                    <a href=n.link class:unread=n.new>
                        <span class="badge"><Glyph icon=Icon::Bell/></span>
                        <span class="grow">
                            <span>{n.new.then(|| view! { <strong class="tag-new">"New "</strong> })}{n.text}</span>
                            <span class="muted">{ago(&n.at)}</span>
                        </span>
                    </a>
                </li>
            }
            .into_any()
        },
    )
}

#[component]
fn Friends() -> impl IntoView {
    let pages = Pages::<api::Happened>::new("/feed", |_| ());
    list(
        pages,
        "Nothing yet. Orders show up here once friends choose to share them.",
        |h| {
            view! {
                <li>
                    <a href=format!("/store/{}", h.shop_id)>
                        <Avatar name=h.friend.clone()/>
                        <span class="grow">
                            <span><strong>{h.friend}</strong> " ordered from " <strong>{h.shop}</strong></span>
                            <span class="muted">{ago(&h.at)}</span>
                        </span>
                    </a>
                </li>
            }
            .into_any()
        },
    )
}

fn list<T: Clone + DeserializeOwned + Send + Sync + 'static>(
    pages: Pages<T>,
    empty: &'static str,
    row: fn(T) -> AnyView,
) -> impl IntoView {
    view! {
        {move || pages.items.get().map(|items| {
            if items.is_empty() && pages.next.get().is_none() {
                view! { <Notice>{empty}</Notice> }.into_any()
            } else {
                view! { <ul class="cards inbox">{items.into_iter().map(row).collect_view()}</ul> }.into_any()
            }
        })}
        {move || pages.error.get().map(|e| if e.status == 401 {
            view! { <p class="notice">"Please " <a href="/login">"log in"</a> " to see your inbox."</p> }.into_any()
        } else {
            view! {
                <ErrorLine message=e.message/>
                <button class="secondary" on:click=move |_| pages.load(|_| ())>"Try again"</button>
            }.into_any()
        })}
        {move || pages.busy.get().then(|| view! { <Notice>"Loading…"</Notice> })}
        {move || (pages.next.get().is_some() && pages.error.get().is_none()).then(|| view! {
            <button class="secondary" disabled=move || pages.busy.get()
                on:click=move |_| pages.load(|_| ())>"Show older"</button>
        })}
    }
}

/// How long ago something happened, in words.
pub fn ago(at: &str) -> String {
    let then = js_sys::Date::parse(at);
    words(((js_sys::Date::now() - then) / 60_000.0) as i64)
}

fn words(minutes: i64) -> String {
    let some = |n: i64, unit: &str| match n {
        1 => format!("1 {unit} ago"),
        n => format!("{n} {unit}s ago"),
    };
    match minutes {
        ..1 => "Just now".to_owned(),
        1..60 => some(minutes, "minute"),
        60..1_440 => some(minutes / 60, "hour"),
        _ => some(minutes / 1_440, "day"),
    }
}

#[cfg(test)]
mod tests {
    use super::{badge, words};

    #[test]
    fn times_read_naturally() {
        for (minutes, want) in [
            (-3, "Just now"), // a phone's clock can be behind
            (0, "Just now"),
            (1, "1 minute ago"),
            (59, "59 minutes ago"),
            (60, "1 hour ago"),
            (1_439, "23 hours ago"),
            (1_440, "1 day ago"),
            (129_000, "89 days ago"),
        ] {
            assert_eq!(words(minutes), want);
        }
    }

    #[test]
    fn the_count_stops_at_99() {
        assert_eq!(badge(0), None);
        assert_eq!(badge(99).as_deref(), Some("99"));
        assert_eq!(badge(100).as_deref(), Some("99+"));
    }
}
