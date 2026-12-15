# Phase 3 demo: riders, dispatch and live tracking

You need the Phase 2 setup, including your Razorpay **test-mode** keys in `.env`, plus `QUESTDB_URL=http://127.0.0.1:9000`.

1. Start the engines: `docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog --profile money --profile delivery up -d --wait`.
2. Build the web app: `cd apps/web && trunk build --release`.
3. Run `cargo run -p api`.
4. In a second terminal, add three delivery areas (Andheri, Bandra, Dadar) with `cargo run -p simulator -- seed`, then start six pretend riders with `cargo run -p simulator -- riders --count 6 --speed 3`. They ride at three times normal speed.
5. Open http://127.0.0.1:8080 at 360 px wide. As the owner: create a shop, add a product, set its stock, and tap the **Shop location** map inside one of the areas.
6. Log out and sign up as a customer. Open the shop, add the product, type an address, tap the map where you are, and pay on Razorpay's test page.
7. You land on the order. Within a few seconds the nearest free rider in that area takes it, and the map shows them riding to the shop and then to you, with their trail behind them. The status changes to **On its way**, then **Delivered**. The order page also shows your 4-digit **delivery code**: a rider or shop must enter it to finish the order (pretend riders look it up themselves).
8. As the owner, the shop's share has moved from **Held** to **Earned**.

Try also: cancel before the rider collects the order (refunded, and the rider is freed), or stop the simulator and pay (the order waits with "Finding a rider near the shop…").

## Adding your own area

Make yourself a Mandi admin, then send the corners in order:

```powershell
cargo run -p api -- make-admin you@example.com
```

`POST /admin/zones` takes `{"name": "Powai", "ring": [{"lat": 19.11, "lon": 72.89}, …]}` with 3 to 200 corners.

## With a real phone

Build and install the rider app as described in [apps/rider/README.md](../../apps/rider/README.md), log in with a Mandi account, and go on duty. You have to be standing inside one of the delivery areas to be offered an order.
