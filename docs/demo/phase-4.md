# Phase 4 demo: late orders and sales reports

You need the Phase 3 setup, plus the Phase 4 lines from `.env.example` in your `.env`. Set `CLICKHOUSE_PASSWORD` to something of your own.

1. Start the engines: `docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog --profile money --profile delivery --profile insight up -d --wait`.
2. Build the web app: `cd apps/web && trunk build --release`.
3. In three terminals, run `cargo run -p api`, `cargo run -p relay` and `cargo run -p projector -- analytics`. The API takes about 20 seconds longer the first time, while RisingWave creates its views.
4. Open your shop's page at 360 px wide. Deliver an order as in [phase-3.md](phase-3.md): it appears under **Sales** when you choose a period again.
5. For a fuller report, make up a month of sales. The shop's id is the last part of its page's address:

   ```powershell
   cargo run -p simulator -- sales --shop YOUR-SHOP-ID --days 30
   ```

6. Pay for an order with no riders running. It shows up under **Late orders** 45 minutes after payment by itself, and leaves the list when it is delivered or cancelled.
7. Make yourself an admin (`cargo run -p api -- make-admin you@example.com`) and open http://127.0.0.1:8080/admin.

## Rebuilding

Both databases only hold copies. This empties the sales reports, including made-up sales, and refills them from the event log:

```powershell
cargo run -p projector -- rebuild analytics
```

For RisingWave, run `drop schema live cascade` against it (`postgres://root@127.0.0.1:4566/dev`) and restart the API.
