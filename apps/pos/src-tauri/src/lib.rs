//! The counter app's window. The screen (apps/pos/ui) only draws; sales, the
//! stock count and every call to Mandi happen in `pos-core`.

use std::{path::PathBuf, sync::Arc, time::Duration};

use domain::PaidBy;
use pos_core::{Fail, Item, Pos, Screen};
use tauri::{Manager, State};
use uuid::Uuid;

/// The API. Set MANDI_API_URL when building, or when starting, to change it.
const API: &str = match option_env!("MANDI_API_URL") {
    Some(url) => url,
    None => "http://127.0.0.1:8080",
};
const SYNC_EVERY: Duration = Duration::from_secs(4);

/// Why the storage couldn't be opened, if it couldn't: the window says so.
type Shared = Arc<Result<Pos, Fail>>;

fn words(e: Fail) -> String {
    e.to_string()
}

/// For the few things that can't wait until later.
fn needs_internet(e: Fail) -> String {
    match e {
        Fail::Offline => "Can't reach Mandi. Check the internet and try again.".to_owned(),
        e => words(e),
    }
}

fn pos(app: &Shared) -> Result<&Pos, String> {
    app.as_ref().as_ref().map_err(|e| e.to_string())
}

/// Everything the screen shows; it asks again every few seconds.
#[tauri::command]
fn screen(app: State<'_, Shared>) -> Result<Screen, String> {
    pos(&app)?.screen().map_err(words)
}

#[tauri::command]
async fn login(app: State<'_, Shared>, email: String, password: String) -> Result<(), String> {
    pos(&app)?
        .login(&email, &password)
        .await
        .map_err(needs_internet)
}

#[tauri::command]
async fn logout(app: State<'_, Shared>) -> Result<(), String> {
    pos(&app)?.logout().await.map_err(words)
}

#[tauri::command]
async fn choose_shop(app: State<'_, Shared>, shop: Uuid) -> Result<(), String> {
    pos(&app)?.choose_shop(shop).await.map_err(needs_internet)
}

#[tauri::command(rename_all = "snake_case")]
fn sell(
    app: State<'_, Shared>,
    items: Vec<Item>,
    paid_by: PaidBy,
    total_paise: i64,
) -> Result<(), String> {
    pos(&app)?.sell(&items, paid_by, total_paise).map_err(words)
}

#[tauri::command]
fn set_counted(app: State<'_, Shared>, product: Uuid, qty: Option<i64>) -> Result<(), String> {
    pos(&app)?.set_counted(product, qty).map_err(words)
}

#[tauri::command]
async fn finish_count(app: State<'_, Shared>) -> Result<(), String> {
    pos(&app)?.finish_count().await.map_err(needs_internet)
}

pub fn run() {
    tauri::Builder::default()
        .setup(|tauri| {
            // MANDI_POS_DATA runs a second counter on one computer.
            let dir = match std::env::var_os("MANDI_POS_DATA") {
                Some(dir) => PathBuf::from(dir),
                None => tauri.path().app_data_dir()?,
            };
            std::fs::create_dir_all(&dir)?;
            let api = std::env::var("MANDI_API_URL").unwrap_or_else(|_| API.to_owned());
            let app: Shared = Arc::new(Pos::open(&dir.join("counter.db"), &api));
            tauri.manage(app.clone());
            tauri::async_runtime::spawn(async move {
                let Ok(pos) = app.as_ref() else { return };
                loop {
                    // Failing is normal offline: the screen says so, and
                    // everything stays saved for the next try.
                    let _ = pos.sync().await;
                    tokio::time::sleep(SYNC_EVERY).await;
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            screen,
            login,
            logout,
            choose_shop,
            sell,
            set_counted,
            finish_count
        ])
        .run(tauri::generate_context!())
        .expect("could not start Mandi Counter");
}
