//! Coupons. Mandi pays for them: the shop and the rider get their full share.
//! Customers pick one in the cart; Mandi's admins make and switch them.

use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use serde_json::json;

use super::{ErrorLine, Notice};
use crate::{api, money};

/// "50% off up to ₹100 + free delivery, on ₹200 or more".
pub fn terms(o: &api::Offer) -> String {
    let mut out = match (o.percent_off, o.free_delivery) {
        (0, _) => "Free delivery".to_owned(),
        (p, false) => format!("{p}% off up to {}", money::rupees(o.max_off_paise)),
        (p, true) => format!(
            "{p}% off up to {} + free delivery",
            money::rupees(o.max_off_paise)
        ),
    };
    if o.min_subtotal_paise > 0 {
        out.push_str(&format!(
            ", on {} or more",
            money::rupees(o.min_subtotal_paise)
        ));
    }
    out
}

/// The offers running now, as chips; tapping one applies it. Shows nothing
/// when there are none or they can't be loaded: the code box still works.
#[component]
pub fn Offers(applied: Signal<Option<String>>, apply: Callback<String>) -> impl IntoView {
    let offers = LocalResource::new(|| api::get::<Vec<api::Offer>>("/coupons"));
    move || {
        match offers.get() {
        Some(Ok(list)) if !list.is_empty() => view! {
            <ul class="offers" aria-label="Offers">
                {list.into_iter().map(|o| {
                    let code = StoredValue::new(o.code.clone());
                    view! {
                        <li>
                            <button type="button" class="offer"
                                aria-pressed=move || (applied.get().as_deref() == Some(code.get_value().as_str())).to_string()
                                on:click=move |_| apply.run(code.get_value())>
                                <strong>{o.code.clone()}</strong>
                                <span>{terms(&o)}</span>
                            </button>
                        </li>
                    }
                }).collect_view()}
            </ul>
        }
        .into_any(),
        _ => ().into_any(),
    }
    }
}

/// Now plus `days`, as the server wants it.
fn days_from_now(days: f64) -> String {
    let d = js_sys::Date::new_0();
    d.set_time(d.get_time() + days * 86_400_000.0);
    String::from(d.to_iso_string())
}

/// Blank is 0; otherwise rupees like 100 or 99.50.
fn rupees_or_zero(s: &str) -> Option<i64> {
    match s.trim() {
        "" => Some(0),
        t => money::parse_rupees(t),
    }
}

/// For Mandi's admins: make coupons, and switch them on or off.
#[component]
pub fn Coupons() -> impl IntoView {
    let list = LocalResource::new(|| api::get::<Vec<api::Offer>>("/admin/coupons"));
    let code = RwSignal::new(String::new());
    let percent = RwSignal::new(String::new());
    let cap = RwSignal::new(String::new());
    let min = RwSignal::new(String::new());
    let days = RwSignal::new("30".to_owned());
    let free = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let on_submit = move |ev: SubmitEvent| {
        ev.prevent_default();
        let pct = match percent.get_untracked().trim() {
            "" => Ok(0),
            t => t.parse::<i64>(),
        };
        let (Ok(pct), Some(cap_p), Some(min_p), Ok(d)) = (
            pct,
            rupees_or_zero(&cap.get_untracked()),
            rupees_or_zero(&min.get_untracked()),
            days.get_untracked().trim().parse::<u32>(),
        ) else {
            error.set(Some(
                "Use whole numbers for the percent and days, and amounts like 100 or 99.50."
                    .to_owned(),
            ));
            return;
        };
        let body = json!({
            "code": code.get_untracked(), "percent_off": pct, "max_off_paise": cap_p,
            "min_subtotal_paise": min_p, "free_delivery": free.get_untracked(),
            "ends_at": days_from_now(f64::from(d)),
        });
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::post_empty("/admin/coupons", &body).await {
                Ok(()) => {
                    for s in [code, percent, cap, min] {
                        s.set(String::new());
                    }
                    free.set(false);
                    list.refetch();
                }
                Err(e) => error.set(Some(e.message)),
            }
            busy.set(false);
        });
    };
    let switch = Callback::new(move |(code, active): (String, bool)| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let path = format!("/admin/coupons/{code}/active");
            if let Err(e) = api::put(&path, &json!({ "active": active })).await {
                error.set(Some(e.message));
            }
            list.refetch();
            busy.set(false);
        });
    });
    let field = |label: &'static str, hint: &'static str, sig: RwSignal<String>| {
        view! {
            <label>{label}
                <input inputmode="decimal" placeholder=hint
                    prop:value=move || sig.get() on:input=move |ev| sig.set(event_target_value(&ev))/>
            </label>
        }
    };

    view! {
        <div class="panel stack">
            <h2>"Coupons"</h2>
            <p class="muted">"Mandi pays every coupon out of its commission. Shops and riders are paid in full. Each customer can use a coupon once."</p>
            <form class="stack" on:submit=on_submit>
                <label>"Code"
                    <input required maxlength="20" autocapitalize="characters" placeholder="WELCOME50"
                        prop:value=move || code.get() on:input=move |ev| code.set(event_target_value(&ev))/>
                </label>
                <div class="pair">
                    {field("% off items", "50", percent)}
                    {field("Up to (₹)", "100", cap)}
                </div>
                <div class="pair">
                    {field("Min order (₹)", "0", min)}
                    {field("Runs for (days)", "30", days)}
                </div>
                <label class="check">
                    <input type="checkbox" prop:checked=move || free.get()
                        on:change=move |ev| free.set(event_target_checked(&ev))/>
                    "Free delivery too (Mandi pays the rider's fee)"
                </label>
                <button type="submit" disabled=move || busy.get()>"Make coupon"</button>
            </form>
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
            {move || match list.get() {
                None => view! { <Notice>"Loading…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(l)) if l.is_empty() => view! { <Notice>"No coupons yet."</Notice> }.into_any(),
                Some(Ok(l)) => view! {
                    <ul class="list">
                        {l.into_iter().map(|o| {
                            let (code, active) = (o.code.clone(), o.active);
                            let ends = o.ends_at.get(..10).unwrap_or(&o.ends_at).to_owned();
                            view! {
                                <li class="line wrap">
                                    <span class="grow">
                                        <strong>{o.code.clone()}</strong> " · " {terms(&o)}<br/>
                                        <span class="muted">{format!("Used {} times · ends {ends}{}", o.uses, if active { "" } else { " · off" })}</span>
                                    </span>
                                    <button class="secondary small" disabled=move || busy.get()
                                        on:click=move |_| switch.run((code.clone(), !active))>
                                        {if active { "Switch off" } else { "Switch on" }}
                                    </button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::terms;
    use crate::api::Offer;

    fn offer(percent_off: i64, max_off_paise: i64, min: i64, free: bool) -> Offer {
        Offer {
            code: "X".into(),
            percent_off,
            max_off_paise,
            min_subtotal_paise: min,
            free_delivery: free,
            ends_at: String::new(),
            active: true,
            uses: 0,
        }
    }

    #[test]
    fn terms_say_what_the_customer_gets() {
        assert_eq!(terms(&offer(0, 0, 0, true)), "Free delivery");
        assert_eq!(terms(&offer(50, 10_000, 0, false)), "50% off up to ₹100");
        assert_eq!(
            terms(&offer(20, 5_000, 20_000, true)),
            "20% off up to ₹50 + free delivery, on ₹200 or more"
        );
    }
}
