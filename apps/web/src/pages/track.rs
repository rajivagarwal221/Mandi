//! The live map on an order: who is bringing it and where they are.

use std::time::Duration;

use leptos::{prelude::*, task::spawn_local};

use super::ErrorLine;
use crate::{
    api,
    map::{Area, Map, Pin, Scene},
};

const REFRESH: Duration = Duration::from_secs(3);

fn headline(t: &api::Tracking) -> Option<String> {
    let rider = t.rider.as_deref().unwrap_or("The rider");
    match t.delivery.as_deref()? {
        "searching" | "offered" => Some("Finding a rider near the shop…".to_owned()),
        "assigned" => Some(format!("{rider} is heading to the shop")),
        "picked_up" => Some(format!("{rider} is bringing your order")),
        "delivered" => Some(format!("{rider} delivered your order")),
        _ => None,
    }
}

fn scene(t: &api::Tracking) -> Scene {
    let mut pins = Vec::new();
    pins.extend(t.shop.map(|p| (Pin::Shop, p)));
    pins.extend(t.drop_off.as_ref().map(|d| (Pin::Home, d.at)));
    // Last, so the rider is drawn on top.
    pins.extend(t.position.map(|p| (Pin::Rider, p.at)));
    Scene {
        zones: vec![Area {
            name: String::new(),
            ring: t.zone.clone(),
        }],
        route: t.route.clone(),
        pins,
    }
}

/// Refreshes itself while the order is under way, and calls `moved` when the
/// order's status changes so the page around it can catch up.
#[component]
pub fn Tracker(order_id: String, status: String, moved: Callback<()>) -> impl IntoView {
    let seen = RwSignal::new(None::<api::Tracking>);
    let error = RwSignal::new(None::<String>);
    let alive = StoredValue::new(true);
    let path = format!("/orders/{order_id}/tracking");
    let live = matches!(status.as_str(), "paid" | "out_for_delivery");
    let refresh = move || {
        let (path, status) = (path.clone(), status.clone());
        spawn_local(async move {
            let got = api::get::<api::Tracking>(&path).await;
            // The person may have left this page meanwhile.
            if alive.try_get_value() != Some(true) {
                return;
            }
            match got {
                Ok(t) => {
                    let changed = t.status != status;
                    seen.set(Some(t));
                    error.set(None);
                    if changed {
                        moved.run(());
                    }
                }
                Err(e) => error.set(Some(e.message)),
            }
        });
    };
    refresh();
    if live && let Ok(timer) = set_interval_with_handle(refresh, REFRESH) {
        on_cleanup(move || timer.clear());
    }
    on_cleanup(move || alive.set_value(false));
    let drawing = Memo::new(move |_| seen.get().as_ref().map(scene).unwrap_or_default());

    view! {
        <div class="panel stack track">
            {move || seen.get().as_ref().and_then(headline).map(|h| view! {
                <p class="live" role="status"><span class="pulse" aria-hidden="true"></span>{h}</p>
            })}
            {move || seen.get().and_then(|t| t.code).map(|c| view! {
                <div class="codebox">
                    <p>"Your delivery code"</p>
                    <strong>{c}</strong>
                    <p class="muted">"Give it only when the order is in your hands. It proves you received it."</p>
                </div>
            })}
            <Map scene=drawing label="Map of the shop, the delivery address and the rider"/>
            {move || error.get().map(|m| view! { <ErrorLine message=m/> })}
        </div>
    }
}
