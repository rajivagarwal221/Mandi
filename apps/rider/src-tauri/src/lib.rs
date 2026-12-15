//! The rider's app. The screen (apps/rider/ui) only draws; the session, GPS
//! and every call to Mandi happen here in Rust, through `rider-core`.

mod gps;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use rider_core::{Fail, Me, Rider};
use serde::Serialize;
use tauri::{Manager, State};

/// The API. On a phone this is the laptop, through `adb reverse` (README).
/// Set MANDI_API_URL when building to change it.
const API: &str = match option_env!("MANDI_API_URL") {
    Some(url) => url,
    None => "http://127.0.0.1:8080",
};
const UPLOAD_EVERY: Duration = Duration::from_secs(4);

pub(crate) struct App {
    rider: Rider,
    /// What's wrong with GPS, in words for the rider; `None` when it works.
    gps_problem: Mutex<Option<String>>,
}

type Shared = Arc<App>;

#[derive(Serialize)]
struct Screen {
    logged_in: bool,
    /// `None` while logged out, offline, or not signed up as a rider.
    me: Option<Me>,
    /// Logged in and reachable, but this account isn't a rider yet.
    needs_sign_up: bool,
    /// Positions saved on the phone that Mandi hasn't received yet.
    waiting: i64,
    gps_problem: Option<String>,
    problem: Option<String>,
}

fn words(e: Fail) -> String {
    e.to_string()
}

/// Everything the screen shows; it asks again every few seconds.
#[tauri::command]
async fn screen(app: State<'_, Shared>) -> Result<Screen, String> {
    let mut s = Screen {
        logged_in: app.rider.logged_in().map_err(words)?,
        me: None,
        needs_sign_up: false,
        waiting: app.rider.waiting().map_err(words)?,
        gps_problem: app.gps_problem.lock().map_or(None, |p| p.clone()),
        problem: None,
    };
    if s.logged_in {
        match app.rider.me().await {
            Ok(me) => {
                s.needs_sign_up = me.is_none();
                s.me = me;
            }
            Err(Fail::LoggedOut) => s.logged_in = false,
            Err(e) => s.problem = Some(words(e)),
        }
    }
    Ok(s)
}

#[tauri::command]
async fn login(app: State<'_, Shared>, email: String, password: String) -> Result<(), String> {
    app.rider.login(&email, &password).await.map_err(words)
}

#[tauri::command]
async fn logout(handle: tauri::AppHandle, app: State<'_, Shared>) -> Result<(), String> {
    gps::stop(&handle);
    app.rider.logout().await.map_err(words)
}

#[tauri::command]
async fn register(app: State<'_, Shared>, name: String) -> Result<Me, String> {
    app.rider.register(&name).await.map_err(words)
}

/// Asking for permission waits for the rider's answer, so keep it off the
/// async threads.
async fn start_gps(handle: &tauri::AppHandle, app: Shared) -> Result<(), String> {
    let handle = handle.clone();
    tauri::async_runtime::spawn_blocking(move || gps::start(&handle, app))
        .await
        .map_err(|e| e.to_string())?
}

/// Going on duty starts GPS; going off duty stops recording it.
#[tauri::command]
async fn set_duty(
    handle: tauri::AppHandle,
    app: State<'_, Shared>,
    on: bool,
) -> Result<Me, String> {
    if on {
        start_gps(&handle, app.inner().clone()).await?;
    }
    let me = app.rider.set_duty(on).await.map_err(words)?;
    if !on {
        gps::stop(&handle);
    }
    Ok(me)
}

#[tauri::command]
async fn step(app: State<'_, Shared>, order: String, step: String) -> Result<Me, String> {
    app.rider.step(&order, &step).await.map_err(words)
}

#[tauri::command]
async fn deliver(app: State<'_, Shared>, order: String, code: String) -> Result<Me, String> {
    app.rider.deliver(&order, &code).await.map_err(words)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_geolocation::init());
    builder
        .setup(|tauri| {
            let dir = tauri.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let app = Arc::new(App {
                rider: Rider::open(&dir.join("rider.db"), API)?,
                gps_problem: Mutex::new(None),
            });
            tauri.manage(app.clone());
            let handle = tauri.handle().clone();
            tauri::async_runtime::spawn(async move {
                // Reopened mid-shift: pick GPS up again without being asked.
                if let Ok(Some(me)) = app.rider.me().await
                    && me.on_duty
                {
                    let _ = start_gps(&handle, app.clone()).await;
                }
                loop {
                    tokio::time::sleep(UPLOAD_EVERY).await;
                    // Failures are normal offline: pings stay saved for the next try.
                    let _ = app.rider.upload().await;
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            screen, login, logout, register, set_duty, step, deliver
        ])
        .run(tauri::generate_context!())
        .expect("could not start Mandi Rider");
}
