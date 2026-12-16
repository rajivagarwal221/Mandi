//! The customer's Android app: Mandi's web pages, plus what only a phone can
//! do. The pages come from the API, so shopping, paying and tracking work
//! exactly as on the web. `offline/index.html` shows first and moves on to them
//! once Mandi can be reached.

#[cfg(target_os = "android")]
mod phone;

use std::collections::BTreeSet;

use domain::Phone;
use tauri::{WebviewUrl, WebviewWindow, WebviewWindowBuilder};

#[cfg(not(target_os = "android"))]
mod phone {
    use tauri::WebviewWindow;

    const NO: &str = "This works only in the Android app.";

    pub fn contacts_allowed(_: &WebviewWindow) -> Result<bool, String> {
        Ok(false)
    }
    pub fn ask_for_contacts(_: &WebviewWindow) -> Result<(), String> {
        Err(NO.to_owned())
    }
    pub fn covered(_: &WebviewWindow) -> Result<bool, String> {
        Ok(false)
    }
    pub fn contact_numbers(_: &WebviewWindow) -> Result<Vec<String>, String> {
        Err(NO.to_owned())
    }
    pub fn share(_: &WebviewWindow, _: String) -> Result<(), String> {
        Err(NO.to_owned())
    }
    pub fn open(_: &WebviewWindow, _: String) -> Result<(), String> {
        Err(NO.to_owned())
    }
}

#[tauri::command(async)]
fn contacts_allowed(window: WebviewWindow) -> Result<bool, String> {
    phone::contacts_allowed(&window)
}

#[tauri::command(async)]
fn ask_for_contacts(window: WebviewWindow) -> Result<(), String> {
    phone::ask_for_contacts(&window)
}

#[tauri::command(async)]
fn covered(window: WebviewWindow) -> Result<bool, String> {
    phone::covered(&window)
}

/// A code for each Indian mobile number in the contact list. This is the only
/// form in which contacts leave this function, so not even Mandi's own pages
/// see a name or a number.
#[tauri::command(async)]
fn contact_hashes(window: WebviewWindow) -> Result<Vec<String>, String> {
    Ok(hashes(&phone::contact_numbers(&window)?))
}

/// The most Mandi accepts at a time.
const MOST: usize = 2_000;

fn hashes(numbers: &[String]) -> Vec<String> {
    let known: BTreeSet<String> = numbers
        .iter()
        .filter_map(|n| Phone::parse(n).ok())
        .map(|p| p.hash())
        .collect();
    known.into_iter().take(MOST).collect()
}

/// Opens a Telegram bot in the Telegram app, or the browser without it.
#[tauri::command(async)]
fn open_telegram(window: WebviewWindow, bot: String) -> Result<(), String> {
    // A page can only ever ask for a Telegram name, not any address.
    if bot.is_empty() || !bot.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("That isn't a Telegram name.".to_owned());
    }
    phone::open(&window, format!("https://t.me/{bot}"))
}

#[tauri::command(async)]
fn share(window: WebviewWindow, text: String) -> Result<(), String> {
    phone::share(&window, text)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default()).build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            contacts_allowed,
            ask_for_contacts,
            covered,
            contact_hashes,
            share,
            open_telegram
        ])
        .run(tauri::generate_context!())
        .expect("could not start Mandi");
}

#[cfg(test)]
mod tests {
    use super::hashes;

    #[test]
    fn contacts_become_codes_once_each() {
        let typed = ["098765 43210", "+91 98765-43210", "022 2345 6789", "Mum"];
        let got = hashes(&typed.map(str::to_owned));
        assert_eq!(got.len(), 1, "one mobile, saved twice: {got:?}");
        assert_eq!(got[0].len(), 64);
    }
}
