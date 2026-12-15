# Mandi Rider (Android)

Tauri 2 + Leptos. The screen is in `ui/`; GPS, the session and every call to Mandi are Rust in `src-tauri/`, built on `crates/rider-core`, which also keeps unsent GPS positions in SQLite until the API has them.

This folder is its own Cargo workspace, so the rest of Mandi builds without the Android tools.

## One-time setup

- Android SDK with an NDK (Android Studio's SDK Manager installs both), and JDK 17 or newer.
- `rustup target add aarch64-linux-android x86_64-linux-android`
- `cargo install tauri-cli --version 2.13.1 --locked`
- In each new terminal, point at them (change the versions to yours):

```powershell
$env:JAVA_HOME = "C:\Program Files\Java\jdk-23"; $env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk"; $env:NDK_HOME = "$env:ANDROID_HOME\ndk\28.2.13676358"
```

## Build and install on a phone

Turn on USB debugging on the phone and plug it in. From this folder:

```powershell
cargo tauri android build --debug --apk --target aarch64
```

```powershell
& "$env:ANDROID_HOME\platform-tools\adb.exe" install -r src-tauri\gen\android\app\build\outputs\apk\universal\debug\app-universal-debug.apk
```

The app talks to `http://127.0.0.1:8080`. This makes that address on the phone reach the API on your laptop over the USB cable, so logins never cross the Wi-Fi unencrypted. Run it again whenever you replug the phone:

```powershell
& "$env:ANDROID_HOME\platform-tools\adb.exe" reverse tcp:8080 tcp:8080
```

To work on the screens without a phone, run `cargo tauri dev` here: the same app opens as a window, without GPS.

## Limits

- GPS is recorded only while the app is open on screen; Android pauses it in the background.
- The app has no HTTPS support yet, so use it only with a local API.
