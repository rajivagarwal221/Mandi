# Mandi for customers (Android)

A Tauri 2 shell around Mandi's own web pages, so shopping, paying, tracking and friends are the same code as on the web. It adds what only a phone can do, in Rust through JNI (`src-tauri/src/phone.rs`): reading contacts, the share sheet and opening Telegram. There is no Kotlin of ours.

- `offline/` is the first page. It moves on to Mandi once it can be reached, and offers to try again if not.
- `src-tauri/capabilities/default.json` lists the only address whose pages may use those features. Razorpay's page opens in the same window and is refused.
- `contact_hashes` is the only way contacts leave Rust, as SHA-256 codes. Not even Mandi's pages see a name or a number.

This folder is its own Cargo workspace, so the rest of Mandi builds without the Android tools.

## Build and install on a phone

The one-time setup is the same as for the rider app: see [apps/rider/README.md](../rider/README.md). Then, from this folder, with the phone plugged in:

```powershell
cargo tauri android build --debug --apk --target aarch64
```

```powershell
& "$env:ANDROID_HOME\platform-tools\adb.exe" install -r src-tauri\gen\android\app\build\outputs\apk\universal\debug\app-universal-debug.apk
```

The app talks to `http://127.0.0.1:8080`. This makes that address on the phone reach the API on your laptop over the USB cable. Run it again whenever you replug the phone:

```powershell
& "$env:ANDROID_HOME\platform-tools\adb.exe" reverse tcp:8080 tcp:8080
```

## Limits

- It needs a connection: the pages aren't kept on the phone.
- Only debug builds may use plain HTTP. Before hosting Mandi, put its HTTPS address in `offline/start.js`, `tauri.conf.json` and `capabilities/default.json`.
- After someone says no to contacts twice, Android stops asking. They have to allow it in the phone's settings.
- On Razorpay's page, buttons that open another app to pay by UPI haven't been tried.
