//! What a shop sees about its business: orders running late right now, and
//! what it has sold. Also the area overview for Mandi's admins.

use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};

use super::{
    ErrorLine, Notice,
    holds::{Flags, HeldOrders},
};
use crate::{api, money};

const REFRESH: Duration = Duration::from_secs(5);

/// Fetches `path` now and every few seconds while the page is open. Keeps the
/// last good answer on screen if a later one fails.
fn polled<T: Clone + Send + Sync + serde::de::DeserializeOwned + 'static>(
    path: String,
) -> (RwSignal<Option<T>>, RwSignal<Option<String>>) {
    let (seen, error) = (RwSignal::new(None), RwSignal::new(None));
    let alive = StoredValue::new(true);
    let refresh = move || {
        let path = path.clone();
        spawn_local(async move {
            let got = api::get::<T>(&path).await;
            if alive.try_get_value() != Some(true) {
                return;
            }
            match got {
                Ok(v) => {
                    seen.set(Some(v));
                    error.set(None);
                }
                Err(e) => error.set(Some(e.message)),
            }
        });
    };
    refresh();
    if let Ok(timer) = set_interval_with_handle(refresh, REFRESH) {
        on_cleanup(move || timer.clear());
    }
    on_cleanup(move || alive.set_value(false));
    (seen, error)
}

/// `LateOrders` refreshes by itself, so an order shows up as it becomes late.
#[component]
pub fn LateOrders(shop_id: String) -> impl IntoView {
    let (seen, error) = polled::<api::Late>(format!("/shops/{shop_id}/insight/late"));
    view! {
        <div class="panel stack">
            <h2>"Late orders"</h2>
            {move || match (seen.get(), error.get()) {
                (None, None) => view! { <Notice>"Checking for late orders…"</Notice> }.into_any(),
                (None, Some(_)) => ().into_any(),
                (Some(l), _) if l.orders.is_empty() => view! {
                    <Notice>{format!("Nothing is late. Orders show up here {} minutes after payment if they haven't arrived.", l.late_after_minutes)}</Notice>
                }.into_any(),
                (Some(l), _) => view! {
                    <p class="muted">"Paid for, and still not delivered. Time since payment:"</p>
                    <ul class="list">
                        {l.orders.into_iter().map(|o| view! {
                            <li class="line">
                                <span class="grow">"Order " {o.order_id.chars().take(8).collect::<String>()} " · " {o.area}</span>
                                <strong class="late">{format!("⚠ {}", waited(o.minutes))}</strong>
                            </li>
                        }).collect_view()}
                    </ul>
                }.into_any(),
            }}
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
        </div>
    }
}

fn waited(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Days to look back, and what to call them.
const RANGES: [(i64, &str); 3] = [(1, "Today"), (7, "7 days"), (30, "30 days")];

/// The day `back` days before today in India, as `2026-12-31`.
fn day(back: i64) -> String {
    const DAY_MS: f64 = 86_400_000.0;
    const INDIA_AHEAD_MS: f64 = 19_800_000.0;
    let at = js_sys::Date::now() + INDIA_AHEAD_MS - back as f64 * DAY_MS;
    let iso: String = js_sys::Date::new(&at.into()).to_iso_string().into();
    iso.chars().take(10).collect()
}

#[component]
pub fn Sales(shop_id: String) -> impl IntoView {
    let days = RwSignal::new(7_i64);
    let report = LocalResource::new(move || {
        let path = format!(
            "/shops/{shop_id}/insight/sales?from={}&to={}",
            day(days.get() - 1),
            day(0)
        );
        async move { api::get::<api::Sales>(&path).await }
    });
    view! {
        <div class="panel stack">
            <h2>"Sales"</h2>
            <div class="tabs" role="group" aria-label="Period">
                {RANGES.map(|(n, label)| view! {
                    <button type="button" class="small" class:secondary=move || days.get() != n
                        aria-pressed=move || (days.get() == n).to_string()
                        on:click=move |_| days.set(n)>{label}</button>
                }).collect_view()}
            </div>
            {move || match report.get() {
                None => view! { <Notice>"Adding up sales…"</Notice> }.into_any(),
                Some(Err(e)) => view! { <ErrorLine message=e.message/> }.into_any(),
                Some(Ok(r)) if r.orders == 0 => {
                    view! { <Notice>"No delivered orders in this period."</Notice> }.into_any()
                }
                Some(Ok(r)) => view! {
                    <p class="figure">{money::rupees(r.paise)}</p>
                    <p class="muted">
                        {format!("from {} delivered order{}, before Mandi's 10% commission", r.orders, if r.orders == 1 { "" } else { "s" })}
                    </p>
                    <h3>"By hour of the day"</h3>
                    <Hours hours=r.by_hour/>
                    <h3>"By area"</h3>
                    <Bars rows=r.by_area.into_iter().map(|a| (a.area, format!("{} orders", a.orders), a.paise)).collect()/>
                    <h3>"Best sellers"</h3>
                    <Bars rows=r.by_product.into_iter().map(|p| (p.title, format!("{} sold", p.qty), p.paise)).collect()/>
                }.into_any(),
            }}
        </div>
    }
}

/// Horizontal bars, each with its name and amount written out.
#[component]
fn Bars(rows: Vec<(String, String, i64)>) -> impl IntoView {
    let most = rows.iter().map(|r| r.2).max().unwrap_or(1).max(1) as f64;
    view! {
        <ul class="bars">
            {rows.into_iter().map(|(name, detail, paise)| view! {
                <li title=format!("{name}: {} ({detail})", money::rupees(paise))>
                    <span class="name">{name.clone()}</span>
                    <span class="amount">{money::rupees(paise)} <span class="muted">" · " {detail.clone()}</span></span>
                    <span class="bar" style=format!("width:{:.1}%", (paise as f64 / most * 100.0).max(1.0))></span>
                </li>
            }).collect_view()}
        </ul>
    }
}

fn hour_name(h: u8) -> String {
    match h {
        0 => "12 am".to_owned(),
        1..=11 => format!("{h} am"),
        12 => "12 pm".to_owned(),
        _ => format!("{} pm", h - 12),
    }
}

/// One column per hour, with a tooltip on each and the same numbers as a table.
#[component]
fn Hours(hours: Vec<api::HourSales>) -> impl IntoView {
    let most = hours.iter().map(|h| h.paise).max().unwrap_or(1).max(1);
    let busiest = hours.iter().find(|h| h.paise == most).map_or(0, |h| h.hour);
    let of = |h: u8| hours.iter().find(|x| x.hour == h).map_or(0, |x| x.paise);
    let columns: Vec<(u8, i64)> = (0..24).map(|h| (h, of(h))).collect();
    let label = format!(
        "Sales by hour. Busiest: {}, {}.",
        hour_name(busiest),
        money::rupees(most)
    );
    view! {
        <p class="muted">{format!("Busiest at {}: {}", hour_name(busiest), money::rupees(most))}</p>
        <div class="hours" role="img" aria-label=label>
            {columns.into_iter().map(|(h, paise)| view! {
                <div class="hour" title=format!("{}: {}", hour_name(h), money::rupees(paise))>
                    <span style=format!("height:{:.1}%", if paise == 0 { 0.0 } else { (paise as f64 / most as f64 * 100.0).max(2.0) })></span>
                </div>
            }).collect_view()}
        </div>
        <div class="hour-axis" aria-hidden="true">
            <span>"12 am"</span><span>"6 am"</span><span>"12 pm"</span><span>"6 pm"</span>
        </div>
        <details>
            <summary>"Show as a table"</summary>
            <table>
                <thead><tr><th>"Hour"</th><th>"Sales"</th></tr></thead>
                <tbody>
                    {hours.into_iter().map(|h| view! {
                        <tr><td>{hour_name(h.hour)}</td><td>{money::rupees(h.paise)}</td></tr>
                    }).collect_view()}
                </tbody>
            </table>
        </details>
    }
}

/// `/admin`: how busy each area is, for Mandi's own admins.
#[component]
pub fn AdminPage() -> impl IntoView {
    let (seen, error) = polled::<api::AdminView>("/admin/insight".to_owned());
    view! {
        <section>
            <h1>"Mandi right now"</h1>
            {move || match (seen.get(), error.get()) {
                (None, None) => view! { <Notice>"Loading…"</Notice> }.into_any(),
                (None, Some(_)) => ().into_any(),
                (Some(v), _) => view! {
                    <p>"Riders free: " <strong>{v.riders.free}</strong> " · busy: " <strong>{v.riders.busy}</strong></p>
                    {if v.areas.is_empty() {
                        view! { <Notice>"No delivery areas yet."</Notice> }.into_any()
                    } else {
                        view! {
                            <table>
                                <thead><tr><th>"Area"</th><th>"Orders, last hour"</th><th>"Late"</th></tr></thead>
                                <tbody>
                                    {v.areas.into_iter().map(|a| view! {
                                        <tr>
                                            <td>{a.area}</td>
                                            <td>{a.orders_last_hour}</td>
                                            <td class:late=a.late != 0>{if a.late == 0 { "0".to_owned() } else { format!("⚠ {}", a.late) }}</td>
                                        </tr>
                                    }).collect_view()}
                                </tbody>
                            </table>
                        }.into_any()
                    }}
                }.into_any(),
            }}
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
            <HeldOrders/>
            <super::coupons::Coupons/>
            <Flags/>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_naturally() {
        assert_eq!(waited(50), "50 min");
        assert_eq!(waited(125), "2 h 5 min");
        let names = [0, 9, 12, 13, 23].map(hour_name);
        assert_eq!(names, ["12 am", "9 am", "12 pm", "1 pm", "11 pm"]);
    }
}
