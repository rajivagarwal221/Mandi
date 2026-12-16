# Phase 7 demo: a shop with no internet

Two counters go offline, sell and count, and end up agreeing. You need a shop with a few products in stock. Only two engine profiles are used.

## Run it

1. Start the engines:

   ```powershell
   docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog up -d --wait
   ```

2. In a terminal, run `cargo run -p api`.
3. Build the counter app once, from `apps/pos`: `cargo tauri build --debug --no-bundle`.
4. Start the first counter: `apps\pos\target\debug\pos.exe`. Log in and choose the shop.
5. Start the second counter in a new PowerShell window, with its own data. On a small laptop, use a second computer instead, or skip it and count on one.

   ```powershell
   $env:MANDI_POS_DATA = "$env:TEMP\mandi-counter-2"; & "apps\pos\target\debug\pos.exe"
   ```

## The demo

6. Stop the API with Ctrl+C. Within a few seconds both counters say **Offline**.
7. On the first, sell two products. The sale is saved: "Offline · 1 to send".
8. On both, open **Count stock** and type how many roses are at that counter, such as 28 and 15. Correct one of them.
9. Close the first counter and open it again. The sale and the numbers are still there.
10. Start the API again. Both counters say **Everything sent**, and each shows the other's number and the total, 43.
11. On one, tap **Finish the count** and then **Set the stock**. Both show the result, and so does the shop's page on the website, along with the sale.

## Without any windows

The same story runs as a test, on real engines:

```powershell
cargo test -p api --test pos
```
