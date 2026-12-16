//! The counter's window: sell, count the shelves, look back at sales. It draws
//! what the Rust side reports and sends back taps; it never talks to the
//! network itself.

use std::{collections::BTreeMap, time::Duration};

use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use ui::money::rupees;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], catch)]
    async fn invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;
}

/// Runs one of the app's Rust commands. Errors are already in plain words.
async fn run<T: DeserializeOwned>(cmd: &str, args: Value) -> Result<T, String> {
    let args = args
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| e.to_string())?;
    let out = invoke(cmd, args).await.map_err(|e| {
        e.as_string()
            .unwrap_or_else(|| "Something went wrong.".to_owned())
    })?;
    serde_wasm_bindgen::from_value(out).map_err(|e| e.to_string())
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Shop {
    id: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Product {
    id: String,
    title: String,
    price_paise: i64,
    stock: i64,
    mine: Option<i64>,
    others: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct PastSale {
    id: String,
    sold_at: String,
    paid_by: String,
    total_paise: i64,
    items: String,
    state: String,
    short: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Change {
    title: String,
    counted: i64,
    reserved: i64,
    sold_since: i64,
    before: i64,
    after: i64,
    outdated: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Finished {
    changes: Vec<Change>,
    unused: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Today {
    sales: i64,
    cash_paise: i64,
    upi_paise: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Screen {
    logged_in: bool,
    shop: Option<Shop>,
    shops: Vec<Shop>,
    products: Vec<Product>,
    waiting: i64,
    count_sent: bool,
    last_count: Option<Finished>,
    today: Today,
    sales: Vec<PastSale>,
    problem: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Sell,
    Count,
    Sales,
}

#[derive(Clone, Copy)]
struct Ctx {
    screen: RwSignal<Option<Screen>>,
    busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    /// Product id → how many the customer is buying.
    cart: RwSignal<BTreeMap<String, i64>>,
    /// The last sale, in words.
    sold: RwSignal<Option<String>>,
}

impl Ctx {
    async fn load(self) {
        match run::<Screen>("screen", json!({})).await {
            Ok(s) => self.screen.set(Some(s)),
            Err(e) => self.error.set(Some(e)),
        }
    }

    fn refresh(self) {
        // A tap in progress will refresh when it's done.
        if !self.busy.get_untracked() {
            spawn_local(self.load());
        }
    }

    /// Sends a tap to Rust, redraws, and then does `then` if it worked.
    fn act(self, cmd: &'static str, args: Value, then: impl FnOnce() + 'static) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.error.set(None);
        spawn_local(async move {
            match run::<Value>(cmd, args).await {
                Ok(_) => then(),
                Err(e) => self.error.set(Some(e)),
            }
            self.load().await;
            self.busy.set(false);
        });
    }

    fn with<T: Default>(self, f: impl FnOnce(&Screen) -> T) -> T {
        self.screen.with(|s| s.as_ref().map(f).unwrap_or_default())
    }

    fn product(self, id: &str) -> Option<Product> {
        self.with(|s| s.products.iter().find(|p| p.id == id).cloned())
    }

    fn ids(self) -> Memo<Vec<(String, String)>> {
        Memo::new(move |_| {
            self.with(|s| {
                s.products
                    .iter()
                    .map(|p| (p.id.clone(), p.title.clone()))
                    .collect()
            })
        })
    }
}

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    let ctx = Ctx {
        screen: RwSignal::new(None),
        busy: RwSignal::new(false),
        error: RwSignal::new(None),
        cart: RwSignal::new(BTreeMap::new()),
        sold: RwSignal::new(None),
    };
    provide_context(ctx);
    ctx.refresh();
    set_interval(move || ctx.refresh(), Duration::from_secs(2));
    // Only which page to show; the pages read the details themselves, so
    // typing isn't interrupted by each refresh.
    let page = Memo::new(move |_| {
        ctx.screen.with(|s| match s {
            None => "loading",
            Some(s) if s.shop.is_some() => "work",
            Some(s) if s.logged_in => "shops",
            Some(_) => "login",
        })
    });

    view! {
        <main>
            {move || ctx.error.get().map(|e| view! { <p class="error" role="alert">{e}</p> })}
            {move || match page.get() {
                "loading" => view! {
                    {move || ctx.error.get().is_none().then(|| view! { <p class="muted">"Loading…"</p> })}
                }.into_any(),
                "login" => view! {
                    <h1>"Mandi Counter"</h1>
                    <Waiting/>
                    <Login/>
                }.into_any(),
                "shops" => view! { <Shops/> }.into_any(),
                _ => view! { <Work/> }.into_any(),
            }}
        </main>
    }
}

/// Sales saved here that Mandi hasn't got, shown before anyone logs in.
#[component]
fn Waiting() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    move || {
        let n = ctx.with(|s| s.waiting);
        (n > 0).then(|| {
            let sales = if n == 1 { "1 sale is".to_owned() } else { format!("{n} sales are") };
            view! { <p class="warn">{sales}" saved on this computer and will be sent after you log in."</p> }
        })
    }
}

#[component]
fn Login() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let (email, password) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        let args = json!({ "email": email.get_untracked(), "password": password.get_untracked() });
        ctx.act("login", args, || {});
    };
    view! {
        <form class="panel narrow" on:submit=submit>
            <label>"Email"
                <input type="email" required autocomplete="username"
                    on:input=move |ev| email.set(event_target_value(&ev))/>
            </label>
            <label>"Password"
                <input type="password" required autocomplete="current-password"
                    on:input=move |ev| password.set(event_target_value(&ev))/>
            </label>
            <button type="submit" disabled=move || ctx.busy.get()>
                {move || if ctx.busy.get() { "Logging in…" } else { "Log in" }}
            </button>
            <p class="muted">"Use your Mandi account. You need internet to log in, but not to sell."</p>
        </form>
    }
}

#[component]
fn Shops() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let shops = Memo::new(move |_| ctx.with(|s| s.shops.clone()));
    view! {
        <h1>"Which shop is this?"</h1>
        <Waiting/>
        <div class="panel narrow">
            {move || if shops.get().is_empty() {
                view! { <p>"You don't work at a shop yet. Create one on the Mandi website, or ask its owner to add you, then log in again."</p> }.into_any()
            } else {
                shops.get().into_iter().map(|s| view! {
                    <button disabled=move || ctx.busy.get()
                        on:click=move |_| ctx.act("choose_shop", json!({ "shop": s.id }), || {})>
                        {s.name}
                    </button>
                }).collect_view().into_any()
            }}
            <button class="quiet" disabled=move || ctx.busy.get()
                on:click=move |_| ctx.act("logout", json!({}), || {})>"Log out"</button>
        </div>
    }
}

#[component]
fn Work() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let tab = RwSignal::new(Tab::Sell);
    let tab_button = move |t: Tab, name: &'static str| {
        view! {
            <button class="tab" aria-pressed=move || (tab.get() == t).to_string()
                on:click=move |_| { ctx.error.set(None); tab.set(t) }>{name}</button>
        }
    };
    let status = move || {
        let (waiting, problem) = ctx.with(|s| (s.waiting, s.problem.clone()));
        match (problem, waiting) {
            (Some(_), 0) => ("off", "Offline".to_owned()),
            (Some(_), n) => ("off", format!("Offline · {n} to send")),
            (None, 0) => ("on", "Everything sent".to_owned()),
            (None, n) => ("on", format!("Sending {n}…")),
        }
    };
    let out = Memo::new(move |_| ctx.with(|s| !s.logged_in));
    view! {
        <header>
            <h1>{move || ctx.with(|s| s.shop.as_ref().map(|s| s.name.clone()))}</h1>
            <span class=move || format!("status {}", status().0) role="status">{move || status().1}</span>
        </header>
        <nav>
            {tab_button(Tab::Sell, "Sell")}
            {tab_button(Tab::Count, "Count stock")}
            {tab_button(Tab::Sales, "Sales")}
        </nav>
        {move || if out.get() {
            view! {
                <details class="warn">
                    <summary>"You've been logged out. Keep selling: log in again to send your sales."</summary>
                    <Login/>
                </details>
            }.into_any()
        } else {
            view! {
                {move || ctx.with(|s| s.problem.clone()).map(|p| view! { <p class="warn">{p}</p> })}
            }.into_any()
        }}
        {move || match tab.get() {
            Tab::Sell => view! { <Sell/> }.into_any(),
            Tab::Count => view! { <CountStock/> }.into_any(),
            Tab::Sales => view! { <Sales/> }.into_any(),
        }}
    }
}

/// A search box and what it leaves of the product list.
fn search(ctx: Ctx) -> (impl IntoView, Memo<Vec<(String, String)>>) {
    let wanted = RwSignal::new(String::new());
    let ids = ctx.ids();
    let shown = Memo::new(move |_| {
        let wanted = wanted.get().trim().to_lowercase();
        let mut all = ids.get();
        all.retain(|(_, title)| title.to_lowercase().contains(&wanted));
        all
    });
    let view = view! {
        <input type="search" placeholder="Find a product" aria-label="Find a product"
            on:input=move |ev| wanted.set(event_target_value(&ev))/>
        {move || shown.get().is_empty().then(|| view! {
            <p class="muted">{if ids.get().is_empty() {
                "This shop has no products yet. Add them on the Mandi website."
            } else {
                "No product has that name."
            }}</p>
        })}
    };
    (view, shown)
}

#[component]
fn Sell() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let (find, shown) = search(ctx);
    let add = move |id: &str, by: i64| {
        ctx.sold.set(None);
        ctx.cart.update(|c| {
            let qty = (c.get(id).copied().unwrap_or(0) + by).clamp(0, 999);
            if qty == 0 {
                c.remove(id);
            } else {
                c.insert(id.to_owned(), qty);
            }
        });
    };
    let lines = move || -> Vec<(Product, i64)> {
        ctx.cart.with(|c| {
            c.iter()
                .filter_map(|(id, qty)| Some((ctx.product(id)?, *qty)))
                .collect()
        })
    };
    let total =
        Memo::new(move |_| -> i64 { lines().iter().map(|(p, qty)| p.price_paise * qty).sum() });
    let pay = move |how: &'static str| {
        let items: Vec<Value> = lines()
            .iter()
            .map(|(p, qty)| json!({ "product_id": p.id, "qty": qty }))
            .collect();
        let paise = total.get_untracked();
        let args = json!({ "items": items, "paid_by": how, "total_paise": paise });
        ctx.act("sell", args, move || {
            ctx.cart.set(BTreeMap::new());
            ctx.sold.set(Some(format!("Sold for {}.", rupees(paise))));
        });
    };
    view! {
        <div class="split">
            <section>
                {find}
                <div class="tiles">
                    <For each=move || shown.get() key=|p| p.clone() let:item>
                        {
                            let (id, title) = item;
                            let id = StoredValue::new(id);
                            let product = Memo::new(move |_| ctx.product(&id.get_value()));
                            view! {
                                <button class="tile" on:click=move |_| add(&id.get_value(), 1)>
                                    <strong>{title}</strong>
                                    <span>{move || product.get().map(|p| rupees(p.price_paise))}</span>
                                    <small class="muted">{move || product.get().map(|p| format!("{} in stock", p.stock))}</small>
                                </button>
                            }
                        }
                    </For>
                </div>
            </section>
            <section class="panel bill" aria-label="This sale">
                {move || {
                    let lines = lines();
                    if lines.is_empty() {
                        return match ctx.sold.get() {
                            Some(done) => view! { <p class="done" role="status">{done}</p> }.into_any(),
                            None => view! { <p class="muted">"Tap what the customer is buying."</p> }.into_any(),
                        };
                    }
                    view! {
                        <ul>
                            {lines.into_iter().map(|(p, qty)| {
                                let id = StoredValue::new(p.id);
                                let over = qty > p.stock;
                                view! {
                                    <li>
                                        <span>{p.title.clone()}</span>
                                        <span class="qty">
                                            <button class="quiet" aria-label=format!("One less {}", p.title)
                                                on:click=move |_| add(&id.get_value(), -1)>"−"</button>
                                            <b>{qty}</b>
                                            <button class="quiet" aria-label=format!("One more {}", p.title)
                                                on:click=move |_| add(&id.get_value(), 1)>"+"</button>
                                        </span>
                                        <span class="sum">{rupees(p.price_paise * qty)}</span>
                                        {over.then(|| view! {
                                            <small class="note">{format!("Mandi only knows of {}. You can still sell it.", p.stock)}</small>
                                        })}
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
                        <p class="big">"Total "{rupees(total.get())}</p>
                        <button disabled=move || ctx.busy.get() on:click=move |_| pay("cash")>"Paid in cash"</button>
                        <button disabled=move || ctx.busy.get() on:click=move |_| pay("upi")>"Paid by UPI"</button>
                        <button class="quiet" on:click=move |_| ctx.cart.set(BTreeMap::new())>"Start again"</button>
                    }.into_any()
                }}
            </section>
        </div>
    }
}

#[component]
fn CountStock() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let (find, shown) = search(ctx);
    let sure = RwSignal::new(false);
    let counted = Memo::new(move |_| {
        ctx.with(|s| {
            s.products
                .iter()
                .filter(|p| p.mine.is_some() || p.others.is_some())
                .count()
        })
    });
    let last = Memo::new(move |_| ctx.with(|s| s.last_count.clone()));
    view! {
        <p>"Type how many you find here. Every counter can count at the same time, even offline; Mandi adds them up."</p>
        {find}
        <ul class="count">
            <For each=move || shown.get() key=|p| p.clone() let:item>
                {
                    let (id, title) = item;
                    let id = StoredValue::new(id);
                    let mine = Memo::new(move |_| ctx.product(&id.get_value()).and_then(|p| p.mine));
                    let others = Memo::new(move |_| ctx.product(&id.get_value()).and_then(|p| p.others));
                    let save = move |typed: String| {
                        let typed = typed.trim().to_owned();
                        let qty = if typed.is_empty() { None } else { typed.parse::<i64>().ok() };
                        if qty.is_none() && !typed.is_empty() {
                            ctx.error.set(Some("Type a whole number.".to_owned()));
                        } else if qty != mine.get_untracked() {
                            ctx.act("set_counted", json!({ "product": id.get_value(), "qty": qty }), || {});
                        }
                    };
                    view! {
                        <li>
                            <label>{title}
                                <input inputmode="numeric" maxlength="6" autocomplete="off"
                                    prop:value=move || mine.get().map(|n| n.to_string()).unwrap_or_default()
                                    on:change=move |ev| save(event_target_value(&ev))/>
                            </label>
                            <span class="muted">
                                {move || others.get().map(|n| format!("Other counters: {n} · together {}", n + mine.get().unwrap_or(0)))}
                            </span>
                        </li>
                    }
                }
            </For>
        </ul>
        {move || (counted.get() > 0).then(|| view! {
            <div class="panel">
                <p>{move || if ctx.with(|s| s.count_sent) {
                    "Your numbers have reached Mandi."
                } else {
                    "Your numbers are saved here and will be sent when you're online."
                }}</p>
                {move || if sure.get() {
                    view! {
                        <p><strong>{format!("This sets Mandi's stock for {} products and ends the count at every counter. ", counted.get())}</strong>
                            "Check that the others are done and online first."</p>
                        <button disabled=move || ctx.busy.get()
                            on:click=move |_| { sure.set(false); ctx.act("finish_count", json!({}), || {}) }>"Set the stock"</button>
                        <button class="quiet" on:click=move |_| sure.set(false)>"Keep counting"</button>
                    }.into_any()
                } else {
                    view! {
                        <button disabled=move || ctx.busy.get() on:click=move |_| sure.set(true)>"Finish the count"</button>
                    }.into_any()
                }}
            </div>
        })}
        {move || last.get().map(|l| view! {
            <section class="panel">
                <h2>"Last finished count"</h2>
                {(!l.unused.is_empty()).then(|| view! {
                    <p class="warn">{format!("Counted here too late to be used: {}. Count them again next time.", l.unused.join(", "))}</p>
                })}
                <ul>{l.changes.iter().map(|c| view! { <li>{explain(c)}</li> }).collect_view()}</ul>
            </section>
        })}
    }
}

/// "Red roses: 18 counted, 2 for online orders. Stock 15 → 16."
fn explain(c: &Change) -> String {
    let mut line = format!("{}: {} counted", c.title, c.counted);
    if c.outdated {
        line.push_str(&format!(
            ". Someone set the stock after that, so it stays at {}.",
            c.after
        ));
        return line;
    }
    if c.reserved > 0 {
        line.push_str(&format!(", {} for online orders", c.reserved));
    }
    if c.sold_since > 0 {
        line.push_str(&format!(", {} sold since", c.sold_since));
    }
    line.push_str(&format!(". Stock {} → {}.", c.before, c.after));
    line
}

/// "17 Dec, 3:05 pm", in the computer's own time.
fn when(iso: &str) -> String {
    let options = js_sys::Object::new();
    for (key, value) in [
        ("day", "numeric"),
        ("month", "short"),
        ("hour", "numeric"),
        ("minute", "2-digit"),
    ] {
        let _ = js_sys::Reflect::set(&options, &key.into(), &value.into());
    }
    js_sys::Date::new(&iso.into())
        .to_locale_string("en-IN", &options)
        .into()
}

#[component]
fn Sales() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let today = Memo::new(move |_| ctx.screen.with(|s| s.as_ref().map(|s| s.today.clone())));
    let sales = Memo::new(move |_| ctx.with(|s| s.sales.clone()));
    view! {
        {move || today.get().map(|t| view! {
            <div class="panel">
                <p class="big">"Today: "{rupees(t.cash_paise + t.upi_paise)}</p>
                <p>{format!("{} sales on this computer · {} in cash · {} by UPI", t.sales, rupees(t.cash_paise), rupees(t.upi_paise))}</p>
            </div>
        })}
        {move || if sales.get().is_empty() {
            view! { <p class="muted">"No sales yet."</p> }.into_any()
        } else {
            view! {
                <ul class="sales">
                    {sales.get().into_iter().map(|s| view! {
                        <li>
                            <span><strong>{rupees(s.total_paise)}</strong>{if s.paid_by == "upi" { " by UPI" } else { " in cash" }}</span>
                            <span>{s.items}</span>
                            <small class="muted">{when(&s.sold_at)}" · "{match s.state.as_str() {
                                "sent" => "sent",
                                "refused" => "not accepted",
                                _ => "waiting to be sent",
                            }}</small>
                            {(s.state == "refused").then(|| view! {
                                <small class="note">"Mandi couldn't record this sale. Correct the stock on the website."</small>
                            })}
                            {(!s.short.is_empty()).then(|| view! {
                                <small class="note">{format!("Mandi thought you had fewer: {}. Count it when you can.", s.short.join(", "))}</small>
                            })}
                        </li>
                    }).collect_view()}
                </ul>
            }.into_any()
        }}
        <button class="quiet" disabled=move || ctx.busy.get()
            on:click=move |_| ctx.act("logout", json!({}), || {})>"Log out"</button>
        <p class="muted">"Anything not sent yet stays on this computer until someone from the shop logs in again."</p>
    }
}
