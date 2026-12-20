//! Friends: adding them, what they may see, and the shops they order from
//! (design §7.7).

use std::time::Duration;

use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use serde_json::{Value, json};

use super::{Avatar, ErrorLine, Notice};
use crate::{
    Session, api, haptics,
    icons::{Glyph, Icon},
    native,
};

/// What every part of the page needs: the page's data, and a way to change
/// something and then load it again.
#[derive(Clone, Copy)]
struct Ctx {
    page: LocalResource<Result<api::Friends, api::ApiError>>,
    busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    done: RwSignal<Option<&'static str>>,
    /// Matches from the contact list. Kept here because the rest of the page is
    /// drawn again after every change, and looking again is limited.
    found: RwSignal<Option<Result<Vec<api::Match>, String>>>,
    /// The matches already asked.
    asked: RwSignal<Vec<String>>,
}

enum Change {
    Put(&'static str, Value),
    Post(String, Value),
    Delete(String),
}

impl Ctx {
    /// Makes a change. `say` is shown once it has worked.
    fn change(self, what: Change, say: Option<&'static str>) {
        self.busy.set(true);
        self.error.set(None);
        self.done.set(None);
        spawn_local(async move {
            let result = match what {
                Change::Put(path, body) => api::put(path, &body).await,
                Change::Post(path, body) => api::post_empty(&path, &body).await,
                Change::Delete(path) => api::delete(&path).await,
            };
            match result {
                Ok(()) => {
                    if say.is_some() {
                        haptics::done();
                    }
                    self.done.set(say);
                    self.page.refetch();
                }
                Err(e) => {
                    haptics::stop();
                    // Already gone: show what's true now. Otherwise leave the
                    // page alone, so nobody has to type everything again.
                    if e.status == 404 {
                        self.page.refetch();
                    }
                    self.error.set(Some(e.message));
                }
            }
            self.busy.set(false);
        });
    }
}

#[component]
pub fn FriendsPage() -> impl IntoView {
    let ctx = Ctx {
        page: LocalResource::new(|| api::get::<api::Friends>("/friends")),
        busy: RwSignal::new(false),
        error: RwSignal::new(None),
        done: RwSignal::new(None),
        found: RwSignal::new(None),
        asked: RwSignal::new(Vec::new()),
    };
    provide_context(ctx);
    view! {
        <section>
            <h1>"Friends"</h1>
            {move || ctx.error.get().map(|m| view! { <ErrorLine message=m/> })}
            {move || ctx.done.get().map(|m| view! { <p class="done" role="status">{m}</p> })}
            {move || match ctx.page.get() {
                None => view! { <Notice>"Loading…"</Notice> }.into_any(),
                Some(Err(e)) if e.status == 401 => view! {
                    <p class="notice">"Please " <a href="/login">"log in"</a> " to see your friends."</p>
                }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(p)) if p.name.is_none() => view! { <Name name=String::new()/> }.into_any(),
                Some(Ok(p)) => view! {
                    {(!p.asking.is_empty()).then(|| view! { <Asking people=p.asking.clone()/> })}
                    <MyFriends people=p.friends.clone()/>
                    <AddFriend/>
                    <Sharing on=p.share_orders/>
                    <Phone page=p.clone()/>
                    <Name name=p.name.clone().unwrap_or_default()/>
                }.into_any(),
            }}
        </section>
    }
}

#[component]
fn Name(name: String) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let first = name.is_empty();
    let name = RwSignal::new(name);
    let save = move |ev: SubmitEvent| {
        ev.prevent_default();
        let body = json!({ "name": name.get_untracked() });
        ctx.change(Change::Put("/me/name", body), Some("Name saved."));
    };
    view! {
        <form class="panel stack" on:submit=save>
            <h2>{if first { "What do friends call you?" } else { "Your name" }}</h2>
            {first.then(|| view! { <p class="muted">"You need a name before adding friends, so they know who is asking."</p> })}
            <label>"Name"
                <input required maxlength="80" autocomplete="name" prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))/>
            </label>
            <button type="submit" disabled=move || ctx.busy.get()>"Save name"</button>
        </form>
    }
}

#[component]
fn Asking(people: Vec<api::Asking>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let answer = move |id: &str, what: &str, say| {
        let path = format!("/friends/requests/{id}/{what}");
        ctx.change(Change::Post(path, json!({})), say);
    };
    view! {
        <div class="panel stack">
            <h2>"Wants to be friends"</h2>
            <ul class="list">
                {people.into_iter().map(|p| {
                    let (yes, no) = (p.id.clone(), p.id);
                    view! {
                        <li class="line wrap">
                            <Avatar name=p.name.clone()/>
                            <span class="grow"><strong>{p.name}</strong> <br/> <span class="muted">{p.email}</span></span>
                            <button class="small" disabled=move || ctx.busy.get()
                                on:click=move |_| answer(&yes, "accept", Some("You're friends now."))>"Accept"</button>
                            <button class="secondary small" disabled=move || ctx.busy.get()
                                on:click=move |_| answer(&no, "decline", None)>"Decline"</button>
                        </li>
                    }
                }).collect_view()}
            </ul>
        </div>
    }
}

#[component]
fn MyFriends(people: Vec<api::Friend>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    view! {
        <div class="panel stack">
            <h2>"Your friends"</h2>
            {if people.is_empty() {
                view! { <Notice>"No friends yet. Add one below."</Notice> }.into_any()
            } else {
                view! {
                    <ul class="list">
                        {people.into_iter().map(|p| view! {
                            <li class="line">
                                <Avatar name=p.name.clone()/>
                                <span class="grow">{p.name}</span>
                                <button class="secondary small" disabled=move || ctx.busy.get()
                                    on:click=move |_| ctx.change(Change::Delete(format!("/friends/{}", p.id)), None)>"Remove"</button>
                            </li>
                        }).collect_view()}
                    </ul>
                }.into_any()
            }}
        </div>
    }
}

#[component]
fn AddFriend() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let email = RwSignal::new(String::new());
    let ask = move |ev: SubmitEvent| {
        ev.prevent_default();
        let body = json!({ "email": email.get_untracked() });
        let say = "Request sent, if they use Mandi. They'll see your name and email.";
        ctx.change(Change::Post("/friends/requests".into(), body), Some(say));
    };
    view! {
        <div class="panel stack">
            <h2>"Add a friend"</h2>
            <form class="stack" on:submit=ask>
                <label>"Their email"
                    <input type="email" required prop:value=move || email.get()
                        on:input=move |ev| email.set(event_target_value(&ev))/>
                </label>
                <button type="submit" disabled=move || ctx.busy.get()>"Send request"</button>
            </form>
            {if native::in_app() {
                view! { <FromContacts/> }.into_any()
            } else {
                view! { <p class="muted">"In the Mandi Android app you can also find friends from your contacts."</p> }.into_any()
            }}
        </div>
    }
}

/// Asks to see the contacts and waits for the answer: `false` means no.
async fn allowed() -> Result<bool, String> {
    if native::contacts_allowed().await? {
        return Ok(true);
    }
    native::ask_for_contacts().await?;
    let mut shown = false;
    for tries in 0..240 {
        pause(Duration::from_millis(500)).await;
        if native::covered().await? {
            shown = true;
        } else if shown || tries >= 20 {
            // Answered, or never shown: Android stops asking after two noes.
            break;
        }
    }
    native::contacts_allowed().await
}

async fn pause(how_long: Duration) {
    let promise = js_sys::Promise::new(&mut |done, _| {
        set_timeout(
            move || {
                let _ = done.call0(&wasm_bindgen::JsValue::NULL);
            },
            how_long,
        );
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

async fn look() -> Result<Vec<api::Match>, String> {
    if !allowed().await? {
        return Err("Mandi can't see your contacts. Everything else works without them. To change this, allow Contacts for Mandi in your phone's settings.".to_owned());
    }
    let hashes = native::contact_hashes().await?;
    api::post("/friends/match", &json!({ "hashes": hashes }))
        .await
        .map_err(|e| e.message)
}

#[component]
fn FromContacts() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let looking = RwSignal::new(false);
    let (found, asked) = (ctx.found, ctx.asked);
    let start = move |_| {
        looking.set(true);
        spawn_local(async move {
            found.set(Some(look().await));
            looking.set(false);
        });
    };
    view! {
        <h3>"Find friends in your contacts"</h3>
        <p class="muted">"Your contacts' names and numbers stay on this phone. Mandi gets a scrambled code for each number, compares it with people who chose to be found, and doesn't keep it."</p>
        <button type="button" class="secondary" disabled=move || looking.get() on:click=start>
            {move || if looking.get() { "Looking…" } else { "Look in my contacts" }}
        </button>
        {move || match found.get() {
            None => ().into_any(),
            Some(Err(m)) => view! { <ErrorLine message=m/> }.into_any(),
            Some(Ok(list)) if list.is_empty() => {
                view! { <Notice>"None of your contacts can be found on Mandi yet."</Notice> }.into_any()
            }
            Some(Ok(list)) => view! {
                <ul class="list">
                    {list.into_iter().map(|m| {
                        let (id, id2) = (m.id.clone(), m.id);
                        let sent = move || asked.with(|a| a.contains(&id));
                        let sent2 = sent.clone();
                        view! {
                            <li class="line">
                                <Avatar name=m.name.clone()/>
                                <span class="grow">{m.name}</span>
                                <button type="button" class="small" disabled=move || ctx.busy.get() || sent()
                                    on:click=move |_| {
                                        asked.update(|a| a.push(id2.clone()));
                                        let body = json!({ "user_id": id2 });
                                        ctx.change(Change::Post("/friends/requests".into(), body), None);
                                    }>{move || if sent2() { "Asked" } else { "Add" }}</button>
                            </li>
                        }
                    }).collect_view()}
                </ul>
            }.into_any(),
        }}
    }
}

#[component]
fn Sharing(on: bool) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    view! {
        <div class="panel stack">
            <h2>"Share where I order"</h2>
            <p class="muted">"Friends see the shop's name and when, never what you bought, what it cost or your address. It covers orders delivered from now on. Switching it off hides everything at once."</p>
            <p>"Sharing is " <strong>{if on { "on" } else { "off" }}</strong></p>
            <button class:secondary=on disabled=move || ctx.busy.get()
                on:click=move |_| ctx.change(Change::Put("/me/sharing", json!({ "on": !on })), None)>
                {if on { "Stop sharing" } else { "Share with friends" }}
            </button>
        </div>
    }
}

#[component]
fn Phone(page: api::Friends) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let found = page.discoverable;
    view! {
        <div class="panel stack">
            <h2>"Phone number"</h2>
            {match (page.phone, page.telegram) {
                (Some(number), _) => view! {
                    <p>{number} " · verified"</p>
                    <p class="muted">{if found {
                        "People who have your number in their contacts can find you."
                    } else {
                        "Nobody can find you by your number."
                    }}</p>
                    <button class="secondary" disabled=move || ctx.busy.get()
                        on:click=move |_| ctx.change(Change::Put("/me/discoverable", json!({ "on": !found })), None)>
                        {if found { "Stop being found" } else { "Let contacts find me" }}
                    </button>
                    <button class="danger" disabled=move || ctx.busy.get()
                        on:click=move |_| ctx.change(Change::Delete("/me/phone".into()), Some("Number removed."))>"Remove number"</button>
                }.into_any(),
                (None, Some(bot)) => view! { <Verify bot=bot/> }.into_any(),
                (None, None) => view! {
                    <Notice>"Phone numbers can't be verified right now. You can still add friends by email."</Notice>
                }.into_any(),
            }}
        </div>
    }
}

#[component]
fn Verify(bot: String) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let code = RwSignal::new(String::new());
    let findable = RwSignal::new(false);
    let link = format!("https://t.me/{bot}");
    let save = move |ev: SubmitEvent| {
        ev.prevent_default();
        let body =
            json!({ "code": code.get_untracked(), "discoverable": findable.get_untracked() });
        ctx.change(
            Change::Post("/me/phone".into(), body),
            Some("Number verified."),
        );
    };
    let open = {
        let bot = bot.clone();
        move |_| {
            let bot = bot.clone();
            spawn_local(async move {
                if let Err(m) = native::open_telegram(&bot).await {
                    ctx.error.set(Some(m));
                }
            });
        }
    };
    view! {
        <p class="muted">"Verify your number so friends can find you. It's free, through Telegram: open our bot, tap “Share my number”, and type the code it gives you here."</p>
        {if native::in_app() {
            view! { <button type="button" class="secondary" on:click=open>"Open " {format!("@{bot}")}</button> }.into_any()
        } else {
            view! { <a class="button secondary" href=link target="_blank" rel="noopener">"Open " {format!("@{bot}")}</a> }.into_any()
        }}
        <form class="stack" on:submit=save>
            <label>"Code from the bot"
                <input required inputmode="numeric" autocomplete="one-time-code" maxlength="12"
                    prop:value=move || code.get()
                    on:input=move |ev| code.set(event_target_value(&ev))/>
            </label>
            <label class="check">
                <input type="checkbox" prop:checked=move || findable.get()
                    on:change=move |ev| findable.set(event_target_checked(&ev))/>
                "Let people who have my number find me"
            </label>
            <button type="submit" disabled=move || ctx.busy.get()>"Verify number"</button>
        </form>
    }
}

/// Shops friends ordered from, for the home page. Shows nothing at all when
/// there is nothing to show, or when it's offline: search matters more.
#[component]
pub fn Picks() -> impl IntoView {
    let session = expect_context::<Session>();
    let picks = LocalResource::new(move || {
        let logged_in = session.me.get().is_some();
        async move {
            if !logged_in {
                return None;
            }
            api::get::<api::Picks>("/picks").await.ok()
        }
    });
    move || {
        let p = picks.get().flatten()?;
        if p.friends.is_empty() && p.circle.is_empty() {
            return None;
        }
        Some(view! {
            {(!p.friends.is_empty()).then(|| view! {
                <h2>"From your friends"</h2>
                <ul class="rail picks">
                    {p.friends.into_iter().enumerate().map(|(i, f)| view! {
                        <li><a class="shopcard" href=format!("/store/{}", f.shop_id)>
                            <span class="band" style=band(i)><Glyph icon=Icon::Store/></span>
                            <span class="body">
                                <strong>{f.shop.clone()}</strong>
                                <span class="muted">{who(&f.friend, f.others)}</span>
                            </span>
                        </a></li>
                    }).collect_view()}
                </ul>
            })}
            {(!p.circle.is_empty()).then(|| view! {
                <h2>"Popular in your circle"</h2>
                <ul class="rail picks">
                    {p.circle.into_iter().enumerate().map(|(i, c)| view! {
                        <li><a class="shopcard" href=format!("/store/{}", c.shop_id)>
                            <span class="band" style=band(i + 3)><Glyph icon=Icon::Store/></span>
                            <span class="body"><strong>{c.shop.clone()}</strong></span>
                        </a></li>
                    }).collect_view()}
                </ul>
            })}
        })
    }
}

/// Each shop card gets one of the aisle colours, in turn.
fn band(i: usize) -> &'static str {
    const BANDS: [&str; 6] = [
        "background:#ffe7d6;color:#c2410c",
        "background:#ddf4e4;color:#15803d",
        "background:#ffe1ec;color:#be185d",
        "background:#e3eeff;color:#1d4ed8",
        "background:#fff3c4;color:#a16207",
        "background:#ece7ff;color:#6d28d9",
    ];
    BANDS[i % BANDS.len()]
}

fn who(friend: &str, others: usize) -> String {
    match others {
        0 => format!("{friend} ordered here lately"),
        1 => format!("{friend} and 1 other friend ordered here lately"),
        n => format!("{friend} and {n} other friends ordered here lately"),
    }
}

/// Sends a shop to someone: Android's share sheet in the app, WhatsApp on the
/// web.
#[component]
pub fn ShareShop(id: String, name: String) -> impl IntoView {
    let origin = window().location().origin().unwrap_or_default();
    let text = format!("{name} on Mandi: {origin}/store/{id}");
    let error = RwSignal::new(None::<String>);
    if native::in_app() {
        let share = move |_| {
            let text = text.clone();
            spawn_local(async move { error.set(native::share(&text).await.err()) });
        };
        view! {
            <button class="secondary small" on:click=share>"Share this shop"</button>
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
        }
        .into_any()
    } else {
        let link = format!(
            "https://wa.me/?text={}",
            String::from(js_sys::encode_uri_component(&text))
        );
        view! { <a class="button secondary small" href=link target="_blank" rel="noopener">"Share on WhatsApp"</a> }
            .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::who;

    #[test]
    fn picks_read_naturally() {
        assert_eq!(who("Priya", 0), "Priya ordered here lately");
        assert_eq!(
            who("Priya", 1),
            "Priya and 1 other friend ordered here lately"
        );
        assert_eq!(
            who("Priya", 2),
            "Priya and 2 other friends ordered here lately"
        );
    }
}
