pub mod auth;
pub mod counter;
pub mod coupons;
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

use crate::icons::{Glyph, for_product};

/// A product photo or, without one, a drawing of its aisle on that aisle's
/// colours.
#[component]
pub fn Photo(key: Option<String>, alt: String) -> impl IntoView {
    match key {
        Some(k) => view! { <img class="photo" src=format!("/images/{k}") alt=alt loading="lazy"/> }
            .into_any(),
        None => {
            let (icon, tone) = for_product(&alt);
            view! { <div class="photo placeholder" style=tone aria-hidden="true"><Glyph icon=icon/></div> }
                .into_any()
        }
    }
}

/// A round initial on one of the aisle colours, the same colour every time
/// for the same name.
#[component]
pub fn Avatar(name: String) -> impl IntoView {
    const TONES: [&str; 6] = [
        "background:#ffe7d6;color:#c2410c",
        "background:#ddf4e4;color:#15803d",
        "background:#ffe1ec;color:#be185d",
        "background:#e3eeff;color:#1d4ed8",
        "background:#fff3c4;color:#a16207",
        "background:#ece7ff;color:#6d28d9",
    ];
    let sum = name.bytes().fold(0usize, |a, b| a.wrapping_add(b.into()));
    let initial = name
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    view! { <span class="avatar" aria-hidden="true" style=TONES[sum % TONES.len()]>{initial}</span> }
}

/// Whole percent saved against the MRP, rounded down so it never claims more
/// than it gives; `None` below 1%.
pub fn percent_off(price: i64, mrp: Option<i64>) -> Option<i64> {
    let m = mrp.filter(|&m| m > price && m > 0)?;
    Some((m - price) * 100 / m).filter(|&off| off >= 1)
}

/// The price, with the MRP struck through after it when there is one.
#[component]
pub fn Price(price: i64, mrp: Option<i64>) -> impl IntoView {
    let mrp = mrp.filter(|&m| m > price);
    view! {
        <p class="price">
            {crate::money::rupees(price)}
            {mrp.map(|m| view! {
                <s class="mrp"><span class="visually-hidden">" MRP "</span>{crate::money::rupees(m)}</s>
            })}
        </p>
    }
}

/// A ribbon for the corner of a product picture: "20% off".
#[component]
pub fn OffTag(price: i64, mrp: Option<i64>) -> impl IntoView {
    percent_off(price, mrp).map(|off| view! { <span class="offtag">{format!("{off}% off")}</span> })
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

#[cfg(test)]
mod tests {
    use super::percent_off;

    #[test]
    fn discounts_are_never_rounded_up() {
        assert_eq!(percent_off(8_000, Some(10_000)), Some(20));
        assert_eq!(percent_off(9_950, Some(10_000)), None); // 0.5%
        assert_eq!(percent_off(6_700, Some(10_000)), Some(33));
        assert_eq!(percent_off(100, Some(100)), None);
        assert_eq!(percent_off(100, Some(90)), None);
        assert_eq!(percent_off(100, None), None);
    }
}
