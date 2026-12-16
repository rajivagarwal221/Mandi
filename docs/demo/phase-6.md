# Phase 6 demo: an inbox and a timeline

You need the Phase 5b setup. This demo doesn't use Neo4j or the Telegram bot.

## Run it

1. Start only the engines this demo needs:

   ```powershell
   docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog --profile money --profile feeds up -d --wait
   ```

2. Check that `.env` has the `CASSANDRA_ADDR` line from `.env.example`.
3. Build the web app: `cd apps/web && trunk build --release`.
4. In separate terminals, run `cargo run -p api`, `cargo run -p relay` and `cargo run -p projector -- feed`.

## The demo

5. Sign up as a shop owner with a product in stock, and in a private window as a customer.
6. As the customer, order and pay. Within 30 seconds the owner's menu shows **Inbox 1**: "New paid order at …". Opening it marks it read.
7. As the owner, deliver the order. The customer's inbox says it was delivered, and tapping that opens the order.
8. Sign up a friend. Add each other under **Friends**: the request and the answer both arrive in the inbox.
9. The friend taps **Share with friends**, orders, and the shop delivers. Your inbox shows it under **Friends' orders**.
10. The friend taps **Stop sharing**. It is gone from your list at once, and then deleted from Cassandra.

Try also:

- Stop Cassandra (`docker stop mandi-cassandra-1`). The inbox says it is offline; ordering still works, and the notices arrive once Cassandra is back.
- Run `cargo run -p projector -- rebuild feed`. Every notice comes back once, and what you had read stays read.
