//! Reads the phone's GPS while the rider is on duty and saves each position.
//! Works while the app is on screen: Android pauses it in the background.

#[cfg(desktop)]
use crate::Shared;

#[cfg(mobile)]
mod phone {
    use std::sync::Mutex;

    use chrono::{DateTime, Utc};
    use domain::Ping;
    use tauri::{AppHandle, plugin::PermissionState};
    use tauri_plugin_geolocation::{GeolocationExt, PositionOptions, WatchEvent};

    use crate::Shared;

    /// Save a position at most this often; phones can report every second.
    const MIN_GAP_MS: i64 = 3_000;

    static WATCHING: Mutex<Option<u32>> = Mutex::new(None);

    fn set_problem(app: &Shared, problem: Option<String>) {
        if let Ok(mut p) = app.gps_problem.lock() {
            *p = problem;
        }
    }

    pub fn start(handle: &AppHandle, app: Shared) -> Result<(), String> {
        let result = begin(handle, &app);
        set_problem(&app, result.clone().err());
        result
    }

    fn begin(handle: &AppHandle, app: &Shared) -> Result<(), String> {
        const OFF: &str = "Turn on Location in your phone's settings, then try again.";
        let mut watching = WATCHING.lock().map_err(|e| e.to_string())?;
        if watching.is_some() {
            return Ok(());
        }
        let geo = handle.geolocation();
        let mut allowed = geo.check_permissions().map_err(|_| OFF)?.location;
        if allowed != PermissionState::Granted {
            allowed = geo.request_permissions(None).map_err(|_| OFF)?.location;
        }
        if allowed != PermissionState::Granted {
            return Err("Mandi needs your precise location while you're on duty. \
                        Allow it in your phone's settings."
                .to_owned());
        }
        let options = PositionOptions {
            enable_high_accuracy: true,
            timeout: 5_000,
            maximum_age: 0,
        };
        let (app, last) = (app.clone(), Mutex::new(0_i64));
        let id = geo
            .watch_position(options, move |event| match event {
                WatchEvent::Position(p) => {
                    set_problem(&app, None);
                    let ms = i64::try_from(p.timestamp).unwrap_or(0);
                    let Ok(mut last) = last.lock() else { return };
                    if ms - *last < MIN_GAP_MS {
                        return;
                    }
                    *last = ms;
                    let ping = Ping {
                        at: DateTime::from_timestamp_millis(ms).unwrap_or_else(Utc::now),
                        lat: p.coords.latitude,
                        lon: p.coords.longitude,
                        accuracy_m: Some(p.coords.accuracy),
                    };
                    if let Err(e) = app.rider.save_ping(&ping) {
                        set_problem(&app, Some(e.to_string()));
                    }
                }
                WatchEvent::Error(e) => set_problem(&app, Some(format!("No GPS signal: {e}"))),
            })
            .map_err(|e| e.to_string())?;
        *watching = Some(id);
        Ok(())
    }

    pub fn stop(handle: &AppHandle) {
        if let Ok(mut watching) = WATCHING.lock()
            && let Some(id) = watching.take()
        {
            let _ = handle.geolocation().clear_watch(id);
        }
    }
}

#[cfg(mobile)]
pub use phone::{start, stop};

/// On a computer the app still runs, for working on the screens.
#[cfg(desktop)]
pub fn start(_: &tauri::AppHandle, app: Shared) -> Result<(), String> {
    if let Ok(mut p) = app.gps_problem.lock() {
        *p = Some("GPS works only in the Android app.".to_owned());
    }
    Ok(())
}

#[cfg(desktop)]
pub fn stop(_: &tauri::AppHandle) {}
