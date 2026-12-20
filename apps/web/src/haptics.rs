//! A small buzz under the finger. Android browsers and Mandi's Android app
//! vibrate; iPhones and desktops don't, and there the press animation in
//! `style.css` is the feedback.

use js_sys::{Array, Function, Reflect};
use leptos::prelude::window;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

fn vibrate(pattern: JsValue) {
    let navigator = window().navigator();
    let Ok(f) = Reflect::get(&navigator, &"vibrate".into()) else {
        return;
    };
    // Some browsers have no `vibrate`, and some refuse before the first tap.
    if let Ok(f) = f.dyn_into::<Function>() {
        let _ = f.call1(&navigator, &pattern);
    }
}

/// Add, −, +, tabs, chips: a tick you can barely feel.
pub fn tap() {
    vibrate(8.into());
}

/// Something worked: two beats.
pub fn done() {
    vibrate(Array::of3(&10.into(), &40.into(), &18.into()).into());
}

/// Something was refused. The words on screen say what; this only draws the eye.
pub fn stop() {
    vibrate(35.into());
}

/// Buzzes for every press of a button or link anywhere in the app, so no page
/// has to remember to.
pub fn on_every_press() {
    let Some(document) = window().document() else {
        return;
    };
    let press = Closure::<dyn Fn(web_sys::Event)>::new(|ev: web_sys::Event| {
        let pressable = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|e| {
                e.closest("button:not(:disabled), a[href], .chip, summary")
                    .ok()
                    .flatten()
            });
        if pressable.is_some() {
            tap();
        }
    });
    let _ =
        document.add_event_listener_with_callback("pointerdown", press.as_ref().unchecked_ref());
    // Lives as long as the page.
    press.forget();
}
