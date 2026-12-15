//! The rider's one screen. It draws what the Rust side reports and sends back
//! taps; it never talks to the network itself.

use std::time::Duration;

use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use ui::{
    map::{Map, Pin, Point, Scene},
    money::rupees,
};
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
struct DropOff {
    address: String,
    at: Point,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Job {
    order_id: String,
    status: String,
    shop_name: String,
    shop: Point,
    trip_m: f64,
    fee_paise: i64,
    drop_off: Option<DropOff>,
    answer_within_secs: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Me {
    name: String,
    on_duty: bool,
    earned_paise: Option<i64>,
    job: Option<Job>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Screen {
    logged_in: bool,
    me: Option<Me>,
    needs_sign_up: bool,
    waiting: i64,
    gps_problem: Option<String>,
    problem: Option<String>,
}

#[derive(Clone, Copy)]
struct Ctx {
    screen: RwSignal<Option<Screen>>,
    busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
}

impl Ctx {
    fn refresh(self) {
        spawn_local(async move {
            match run::<Screen>("screen", json!({})).await {
                // A tap in progress will refresh when it's done.
                Ok(s) if !self.busy.get_untracked() => self.screen.set(Some(s)),
                Ok(_) => {}
                Err(e) => self.error.set(Some(e)),
            }
        });
    }

    /// Sends a tap to Rust, then redraws whatever came of it.
    fn act(self, cmd: &'static str, args: Value) {
        self.busy.set(true);
        self.error.set(None);
        spawn_local(async move {
            if let Err(e) = run::<Value>(cmd, args).await {
                self.error.set(Some(e));
            }
            self.busy.set(false);
            self.refresh();
        });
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
    };
    provide_context(ctx);
    ctx.refresh();
    set_interval(move || ctx.refresh(), Duration::from_secs(3));
    // Only which page to show; the pages read the details themselves, so
    // typing isn't interrupted by each refresh.
    let page = Memo::new(move |_| {
        ctx.screen.with(|s| match s {
            None => "loading",
            Some(s) if !s.logged_in => "login",
            Some(s) if s.needs_sign_up => "sign-up",
            Some(_) => "work",
        })
    });

    view! {
        <main>
            // First, where a rider will see it.
            {move || ctx.error.get().map(|e| view! { <p class="error" role="alert">{e}</p> })}
            {move || match page.get() {
                "loading" => view! { <p class="muted">"Loading…"</p> }.into_any(),
                "login" => view! { <Login/> }.into_any(),
                "sign-up" => view! { <SignUp/> }.into_any(),
                _ => view! { <Work/> }.into_any(),
            }}
        </main>
    }
}

#[component]
fn Login() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let (email, password) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        ctx.act(
            "login",
            json!({ "email": email.get_untracked(), "password": password.get_untracked() }),
        );
    };
    view! {
        <h1>"Mandi Rider"</h1>
        <form class="panel" on:submit=submit>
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
            <p class="muted">"Use your Mandi account. New? Create one on the Mandi website first."</p>
        </form>
    }
}

#[component]
fn SignUp() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let name = RwSignal::new(String::new());
    let submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        ctx.act("register", json!({ "name": name.get_untracked() }));
    };
    view! {
        <h1>"Deliver with Mandi"</h1>
        <form class="panel" on:submit=submit>
            <label>"Your name, as customers will see it"
                <input required maxlength="80" autocomplete="name"
                    on:input=move |ev| name.set(event_target_value(&ev))/>
            </label>
            <button type="submit" disabled=move || ctx.busy.get()>"Start"</button>
            <button type="button" class="quiet" on:click=move |_| ctx.act("logout", json!({}))>"Log out"</button>
        </form>
    }
}

#[component]
fn Work() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Memo::new(move |_| ctx.screen.get().and_then(|s| s.me));
    let notice = move |pick: fn(&Screen) -> Option<String>| {
        move || {
            ctx.screen
                .get()
                .and_then(|s| pick(&s))
                .map(|m| view! { <p class="error" role="alert">{m}</p> })
        }
    };
    view! {
        {notice(|s| s.problem.clone())}
        {move || match me.get() {
            None => view! { <h1>"Mandi Rider"</h1> }.into_any(),
            Some(m) => {
                let on = m.on_duty;
                let has_job = m.job.is_some();
                view! {
                    <h1>"Hi, " {m.name}</h1>
                    {m.job.map(|j| view! { <JobCard job=j/> })}
                    {(on && !has_job).then(|| view! {
                        <div class="panel">
                            <p class="duty">"You're on duty"</p>
                            <p class="muted">"Keep this app open. Orders near you will show up here."</p>
                        </div>
                    })}
                    <div class="panel">
                        <p>"Earned so far: "
                            <span class="big">{m.earned_paise.map_or("not available".to_owned(), rupees)}</span>
                        </p>
                        {(!has_job).then(|| view! {
                            <button class:quiet=on disabled=move || ctx.busy.get()
                                on:click=move |_| ctx.act("set_duty", json!({ "on": !on }))>
                                {if on { "Go off duty" } else { "Go on duty" }}
                            </button>
                        })}
                    </div>
                }.into_any()
            }
        }}
        {notice(|s| s.gps_problem.clone())}
        {move || ctx.screen.get().filter(|s| s.waiting > 5).map(|s| view! {
            <p class="muted">{format!("{} positions saved on this phone, waiting to be sent.", s.waiting)}</p>
        })}
        <button class="quiet" disabled=move || ctx.busy.get()
            on:click=move |_| ctx.act("logout", json!({}))>"Log out"</button>
    }
}

#[component]
fn JobCard(job: Job) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let offered = job.status == "offered";
    let (title, go, next) = match job.status.as_str() {
        "offered" => ("New order", "Accept", "accept"),
        "assigned" => ("Collect the order", "I have the order", "pickup"),
        _ => ("Bring it to the customer", "Delivered", "deliver"),
    };
    let order = StoredValue::new(job.order_id);
    let code = RwSignal::new(String::new());
    let tap = move |step: &'static str| {
        let order = order.get_value();
        if step == "deliver" {
            ctx.act(
                "deliver",
                json!({ "order": order, "code": code.get_untracked() }),
            );
        } else {
            ctx.act("step", json!({ "order": order, "step": step }));
        }
    };
    let mut pins = vec![(Pin::Shop, job.shop)];
    pins.extend(job.drop_off.as_ref().map(|d| (Pin::Customer, d.at)));
    let scene = Signal::stored(Scene {
        pins,
        ..Default::default()
    });
    view! {
        <div class="panel">
            <h2>{title}</h2>
            <p>"From " <strong>{job.shop_name}</strong></p>
            {job.drop_off.map(|d| view! { <p>"To " <strong>{d.address}</strong></p> })}
            <p>{format!("{:.1} km from shop to customer", job.trip_m / 1000.0)} " · " <strong>{rupees(job.fee_paise)}</strong></p>
            {job.answer_within_secs.map(|s| view! { <p class="muted">{format!("Answer within {s} seconds")}</p> })}
            {(!offered).then(|| view! { <Map scene=scene label="The shop and the customer's address"/> })}
            {(next == "deliver").then(|| view! {
                <label>"Customer's 4-digit code"
                    <input inputmode="numeric" maxlength="4" autocomplete="off"
                        on:input=move |ev| code.set(event_target_value(&ev))/>
                </label>
            })}
            <button disabled=move || ctx.busy.get() on:click=move |_| tap(next)>{go}</button>
            {(next != "deliver").then(|| view! {
                <button class="quiet" disabled=move || ctx.busy.get() on:click=move |_| tap("decline")>
                    {if offered { "No thanks" } else { "Hand it back" }}
                </button>
            })}
        </div>
    }
}
