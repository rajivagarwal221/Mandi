# Mandi Counter (Windows)

Tauri 2 + Leptos. The screen is in `ui/`; sales, the stock count and every call to Mandi are in `crates/pos-core`, which keeps them in SQLite until the API has them.

This folder is its own Cargo workspace, so the rest of Mandi builds without Tauri.

## Build and run

One-time setup: `cargo install tauri-cli --version 2.13.1 --locked`. Then, from this folder:

```powershell
cargo tauri build --debug --no-bundle
```

```powershell
& "target\debug\pos.exe"
```

`cargo tauri build` without those options also makes an installer; the first time, it downloads the free NSIS tool to do so.

## Settings

| Variable | What it does |
|---|---|
| `MANDI_API_URL` | Where Mandi is, when building or starting the app. Default `http://127.0.0.1:8080`. |
| `MANDI_POS_DATA` | A different folder for the app's data, to run a second counter on one computer. |

## Limits

- Logging in, choosing the shop and finishing a count need internet. Selling and counting don't.
- A sale can't be undone in the app. Correct the stock on the website or with a count.
- The session token is kept in the app's data folder, readable by anyone using that Windows account.
- The app has no HTTPS support yet, so use it only with a local API.
