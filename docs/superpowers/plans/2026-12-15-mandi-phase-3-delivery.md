# Mandi Phase 3 (Delivery) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Simulated riders move, the nearest free one is offered a paid order, and the customer watches the delivery on a map; a real rider can do the same from an Android app.

**Architecture:** Postgres owns zones (PostGIS polygons), shop and drop-off points, riders and deliveries. Riders send GPS batches to the API, which keeps only the newest position in Redis GEO and the history in QuestDB. A dispatcher loop inside the API offers each paid order to the nearest free rider in its zone; the rider accepts, picks up and delivers, and delivery posts the TigerBeetle hold and pays the rider from the rider pool. The rider app is Tauri 2 + Leptos: all HTTP and GPS run in Rust, and unsent pings wait in SQLite.

**Tech Stack:** QuestDB 10.3.0 (`questdb-rs` 7.3 to write, HTTP `/exec` to read), Redis GEO, PostGIS, Tauri 2.13, `tauri-plugin-geolocation` 2, `rusqlite` (bundled).

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (§5, §6 rows 1/2/6, §7.2 step 6, §7.3, §7.8 rider, §8, §12 row 3, R5).

## Global Constraints

- Application code is Rust. Everything is free and self-hosted.
- One owner per fact: Postgres (zones, riders, deliveries), QuestDB (GPS history), Redis (latest position only), TigerBeetle (rider earnings).
- Access is enforced on the server: a rider acts only on their own offer or delivery, a customer tracks only their own order; everyone else gets 404.
- The customer sees the rider's position only while the rider is on their order.
- Retrying any step (ping batch, accept, pickup, deliver) never moves money or stock twice.
- The API still starts without the `delivery` profile. Web: 360 px, loading/empty/error states. fmt, clippy `-D warnings`, tests on real engines.

## Rulings made in this plan (Rajiv to check)

1. **An order's zone** is the zone that contains both the shop and the drop-off. Checkout needs an address and a point; a drop-off outside the shop's zone is refused (`outside_zone`).
2. **New order status `out_for_delivery`**, set at pickup. After pickup nobody can cancel.
3. **Offers last 45 s.** A rider who declines or lets one lapse isn't offered that order again for 10 minutes.
4. **Riders sign themselves up**; there is no approval step.
5. **Shops can still deliver an order themselves** while no rider has accepted it; the ₹30 then stays in the rider pool.
6. **Rider pay:** on delivery, ₹30 moves from the rider pool to the rider's own TigerBeetle account (id = user id).
7. **The dispatcher polls Postgres every 2 s inside the API.** Postgres rows decide who wins a race, so a crash loses nothing.
8. **GPS history is deleted after 30 days** (QuestDB TTL): it is people's location data.
9. **Before accepting, a rider sees the shop and distances, not the customer's address.**
10. **Platform admins create zones** through `POST /admin/zones`; `cargo run -p api -- make-admin <email>` grants the flag. No admin page yet.
11. **The rider app is its own Cargo workspace**, so the main build and CI don't need the Android tools.
12. **`tauri-plugin-geolocation` contains Kotlin.** We write none; it is an official dependency, and Tauri's generated Android shell already has some.
13. **Fridge sensors (QuestDB's second job) and GPS events on NATS wait** until a phase reads them.

14. **Added after studying real incidents** (DoorDash fake deliveries, Razorpay 2022, McDonald's India): delivery codes, pickup by GPS, asking Razorpay about every payment, a retried refund queue, at most 3 unpaid orders per customer, and orders taken back from silent riders.

## Review Focus

1. Two dispatch passes at once, or one rider nearest to two orders → never two riders on an order, never two orders on a rider. (Task 3.)
2. Cancel racing pickup → exactly one wins; money is voided only if the cancel wins. (Tasks 3, 5.)
3. An offline batch arriving late → history filled in, live position not moved backwards. (Task 4.)
4. Another rider, or the customer, calling accept/pickup/deliver → 404, nothing changes. (Task 5.)
5. GPS with impossible coordinates or a clock in the future → that ping skipped, the rest kept, so a phone's buffer never jams. (Task 5.)

---

### Task 1: Engines and env
Compose `questdb` (profile `delivery`), `.env.example` `QUESTDB_URL`, TigerBeetle memory limit 1 GB → 1.5 GB (it was OOM-killed on restart).
- [ ] `up --wait` with all profiles, restart TigerBeetle three times → Expected: healthy each time.

### Task 2: Domain
`geo.rs`: `LatLon::new(lat, lon) -> Result<_, DomainError::InvalidLocation>`, `distance_m`. `delivery.rs`: `DeliveryStatus { Searching, Offered, Assigned, PickedUp, Delivered, Cancelled }`, `DropOff { address 1..=200 chars, at }`. `OrderStatus::OutForDelivery`. `Ping { at, lat, lon, accuracy_m }` with `usable(now)`.
- [ ] Unit tests first.

### Task 3: Postgres
`0003_delivery.sql`; `pg/zones.rs`, `pg/riders.rs`, `pg/deliveries.rs`; orders gain the drop-off and zone. Partial unique index: one active delivery per rider. `orders::start_transition` returns a guard that commits after the ledger call.
- [ ] Tests: zone lookup; paid order gets a delivery row; two riders / two orders races; lapse and re-offer; cancel vs pickup.

### Task 4: Redis GEO and QuestDB
`positions.rs`: `update` (newest wins, atomically), `get`, `nearby(center, radius_m)` (fresh within 60 s only), `remove`. `tracks.rs`: `ensure_table`, `append(rider, pings)`, `route(rider, from, to)`.
- [ ] Tests: nearest first; older ping ignored; stale rider left out; batch sent twice stored once.

### Task 5: API
`Ledger::pay_rider`, `rider_balance`. Routes: `GET /zones`, `POST /admin/zones`, `PUT /shops/{id}/location`, `GET|POST /riders/me`, `PUT /riders/me/duty`, `POST /riders/me/pings`, `POST /deliveries/{oid}/accept|decline|pickup|deliver`, `GET /orders/{oid}/tracking`; checkout takes a drop-off; `dispatch_once`.
- [ ] `apps/api/tests/delivery.rs`: the phase demo end to end, plus the Review Focus cases.

### Task 6: Web
SVG map component; drop-off picker at checkout; shop location picker; live tracking on the order page.

### Task 7: Simulator
`apps/simulator`: `seed` (zones) and `riders --count N --speed X` (fixed seed, API only, loopback only).

### Task 8: Rider app
`apps/rider` (Tauri 2): log in, go on duty, accept, pick up, deliver; GPS buffered in SQLite.
- [ ] Buffer tests; debug APK builds; run on an emulator if memory allows.

### Task 9: CI, README, demo doc, full run, self-review
