# Mandi Phase 4 (Insight) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A shop sees its late orders the moment they become late, and reports of what it sold by hour, zone and product. Platform admins see demand and free riders per zone.

**Architecture:** Order, delivery and rider events already flow from the Postgres outbox to NATS. Two readers use them: a new `analytics` projector writes facts to ClickHouse for reports, and RisingWave reads NATS itself and keeps live views. The API reads both and checks access; the browser never talks to either engine.

**Tech Stack:** ClickHouse 26.8 (`clickhouse` crate, HTTP), RisingWave v3.1.2-nodwp (NATS JetStream source, read with `sqlx`), Leptos, SVG charts.

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (§3, §6 rows 7 and 12, §7.1, §7.5, §9, §11, §12 row 4, R2).

## Measured before planning (2026-12-15, this laptop)

| Engine | Cap | Result |
|---|---|---|
| ClickHouse 26.8 | 700 MB | About 400–510 MB idle. Inserted 1M rows and aggregated them with `final` in 1.8 s in total. |
| RisingWave v3.1.2 | 2 GB | Ready in 6 s; `docker stats` showed 45–75 MB. Read JetStream history, updated live, kept a re-sent event once, and continued after a restart. |

RisingWave needs `deploy/risingwave/risingwave.toml`: `sstable_size_mb = 32` and `compactor_memory_limit_mb = 256`. With the defaults it wants about 6.4 GB and panics below that. Also `--cpus 4` (its free licence covers 4 cores) and `telemetry_enabled = false`. v3.1.2 logs "failed to ack" for NATS messages (RisingWave issue 27724) although the data arrives.

## Global Constraints

- Application code is Rust. Everything is free and self-hosted.
- ClickHouse and RisingWave are projections: either can be deleted and rebuilt from NATS.
- **Neither stores who the customer is or where they live:** no customer id, address, drop-off point or payment id. Order events carry all of these, so each reader picks only the fields it needs.
- A shop member sees only their own shop; the zone and rider views are for platform admins. Everyone else gets 404 or 403.
- The API still starts without the `insight` profile; its routes answer 503.
- Money is integer paise. Hours and days are Asia/Kolkata.
- Web: 360 px; loading, empty and error states. fmt, clippy `-D warnings`, tests on real engines.
- On Rajiv's laptop: plugged in, one heavy job at a time, `CARGO_BUILD_JOBS=6`, never the Android emulator with Docker.

## Rulings made in this plan (Rajiv to check)

1. **Late** means paid, and not delivered, cancelled or expired 45 minutes later. Fixed for now, not set per shop.
2. **Events gain what the views need:** order events get `zone_id`; new `rider.on_duty` and `rider.off_duty` events go through the outbox. Older events without a zone are shown as "Unknown area".
3. **Sales are counted when delivered**, at the item subtotal, because that is when the shop has earned them. Reports show the subtotal before Mandi's 10% commission, and say so.
4. **View facts are left out:** the design lists "order, view and delivery facts", but nothing records page views, and no page asks for them.
5. **RisingWave reads NATS directly**, as the design hoped (R2). Its tables keep the event id as primary key, so a re-sent event counts once.
6. **The dashboard asks again every 5 seconds**, like order tracking.
7. **Fridge-temperature sensors still wait:** they are not in this phase's demo.

8. **Added while building:** made-up demo sales go straight to ClickHouse, not through NATS, so they never enter Mandi's permanent event log. A new `delivery.released` event tells the live view when a rider hands an order back. Admins get a small `/admin` page.
9. **RisingWave's views are created one at a time.** v3.1.2 stalled when two sets were created at once, so the API gives up after 90 seconds and starts without them.

## Review Focus

1. The same event delivered twice, or a full rebuild → the same totals. (Tasks 3, 4.)
2. Events out of order (delivered seen before paid) → the order is never shown late. (Task 4.)
3. A member of shop A asking for shop B's report → 404, and no number of B's in any reply. (Task 5.)
4. A sale at 00:10 IST → counted on that day and hour in IST, not UTC. (Task 3.)
5. ClickHouse or RisingWave down → its panel says so; orders, payments and delivery carry on. (Tasks 5, 6.)

---

### Task 1: Engines
Compose profile `insight`: `clickhouse` (host port 8123 on 127.0.0.1, 700 MB; its native port 9000 stays unpublished because QuestDB uses 9000) and `risingwave` (4566 on 127.0.0.1, 2 GB, 4 CPUs, config above). `.env.example`: `CLICKHOUSE_URL`, `CLICKHOUSE_USER`, `CLICKHOUSE_PASSWORD`, `CLICKHOUSE_DB`, `RISINGWAVE_URL`. ClickHouse's health check must use the container's own address: its first-run setup server listens only on localhost.
- [ ] `up --wait` for `core` + `insight`, twice → Expected: healthy both times.

### Task 2: Events carry what the views need
`Order` gains `zone_id: Option<ZoneId>`; `riders::set_duty` writes `rider.on_duty` / `rider.off_duty` `{ rider_id }` in the same transaction, only when the state really changes.
- [ ] Tests first: a placed order's event has its zone; setting duty on twice writes one event; a refused "off duty" writes none.

### Task 3: ClickHouse adapter and `analytics` projector
`adapters::analytics::Analytics`: `connect`, `ensure_tables`, `record_sale(event_id, at, shop, zone, lines, subtotal)`, `sales_by_hour(shop, day)`, `by_zone(shop, from, to)`, `by_product(shop, from, to)`, `clear`, `ping`. Table `sale_lines` is `ReplacingMergeTree` ordered by `(shop_id, delivered_at, order_id, product_id)`. Projector `analytics`: `order.delivered` → one row per line; the same run and rebuild commands as `search`.
- [ ] Tests: totals match a hand-worked example; every event sent twice gives the same totals; a rebuild gives the same totals; 00:10 IST lands on the right day.

### Task 4: RisingWave views
`adapters::live::Live`: `connect` creates the sources and views if missing. Views: `late_orders` (shop, zone, order, paid at), `demand_5m` (zone, window start, orders placed), `riders_now` (free, busy). Each view works from the earliest time of each event kind per order, so the order of arrival doesn't matter.
- [ ] First check that `now()` works in the late-order view on v3.1.2; if not, the view keeps `paid_at` and the API compares it with the clock.
- [ ] Tests: an order becomes late and stops being late when delivered; delivered arriving before paid is never late; a rider with an order counts as busy.

### Task 5: API
`GET /shops/{id}/insight/late` and `GET /shops/{id}/insight/sales?from&to` (new permission `ViewInsight`, all roles; at most 92 days). `GET /admin/insight` (admins). `/health` gains both engines.
- [ ] `apps/api/tests/insight.rs`: the phase demo end to end, plus the Review Focus cases.

### Task 6: Web
A dashboard on the shop page: late orders live, and sales by hour, area and product as SVG bar charts with the numbers shown as text. Each panel has its own loading, empty and error state.

### Task 7: Simulator, CI, docs
`simulator sales --shop <id> --days N` writes seeded past sales to ClickHouse for demos, loopback only. CI starts the `insight` profile. README, `docs/demo/phase-4.md`, full run, self-review.
