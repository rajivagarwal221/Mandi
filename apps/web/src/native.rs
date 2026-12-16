//! What the pages can do only inside Mandi's Android app (apps/customer), by
//! asking its Rust side.

use js_sys::{Function, JSON, Promise, Reflect};
use leptos::prelude::window;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

/// The app's bridge; missing in a normal browser.
fn bridge() -> Option<JsValue> {
    let tauri = Reflect::get(&window(), &"__TAURI__".into()).ok()?;
    let core = Reflect::get(&tauri, &"core".into()).ok()?;
    core.is_object().then_some(core)
}

pub fn in_app() -> bool {
    bridge().is_some()
}

async fn invoke<T: DeserializeOwned>(command: &str, args: Value) -> Result<T, String> {
    let odd = || "The app didn't answer. Close it and open it again.".to_owned();
    let call = || -> Result<Promise, JsValue> {
        let core = bridge().ok_or(JsValue::NULL)?;
        let invoke: Function = Reflect::get(&core, &"invoke".into())?.dyn_into()?;
        let args = JSON::parse(&args.to_string())?;
        invoke.call2(&core, &command.into(), &args)?.dyn_into()
    };
    let promise = call().map_err(|_| odd())?;
    let answer = JsFuture::from(promise)
        .await
        .map_err(|e| e.as_string().unwrap_or_else(odd))?;
    let text = JSON::stringify(&answer).ok().and_then(|s| s.as_string());
    serde_json::from_str(text.as_deref().unwrap_or("null")).map_err(|_| odd())
}

pub async fn contacts_allowed() -> Result<bool, String> {
    invoke("contacts_allowed", json!({})).await
}

/// Shows Android's question, and returns without waiting for the answer.
pub async fn ask_for_contacts() -> Result<(), String> {
    invoke("ask_for_contacts", json!({})).await
}

/// Whether something, such as that question, is covering the app right now.
pub async fn covered() -> Result<bool, String> {
    invoke("covered", json!({})).await
}

/// A code for each contact's number, made on the phone. The numbers
/// themselves never reach this page, let alone Mandi.
pub async fn contact_hashes() -> Result<Vec<String>, String> {
    invoke("contact_hashes", json!({})).await
}

pub async fn share(text: &str) -> Result<(), String> {
    invoke("share", json!({ "text": text })).await
}

pub async fn open_telegram(bot: &str) -> Result<(), String> {
    invoke("open_telegram", json!({ "bot": bot })).await
}
