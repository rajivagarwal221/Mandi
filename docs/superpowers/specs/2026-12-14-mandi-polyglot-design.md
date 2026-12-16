# Mandi: a Rust commerce and delivery platform built on 14 database types

Date: 2026-12-14
Status: approved by Rajiv on 2026-12-14; reviewed and corrected the same day
Folder: `C:\Users\araji\AI\Database`

## 1. Intent

Mandi lets Mumbai's neighbourhood shops (florists, kitchens, kirana stores) sell online. Shops list products, customers order, riders deliver, and money settles between all three.

The real purpose is to learn, and to show, **when each type of database is the right tool**. Every database type in the table in section 6 gets a job it is actually good at, and the research layer (section 10) measures each one against plain PostgreSQL. The finished project should support three claims:

1. "I built a working system on 14 database types, in Rust."
2. "I can explain why each one is there and what happens if you remove it."
3. "I measured it": a report with numbers, not opinions.

Audience: recruiters (portfolio), professors (the research report), and possibly ONJI clients later (it fits shops like Sidhi Florals and Aahar).

## 2. Goals, non-goals, anti-goals

**Goals**
- Each of the 14 types owns real data or does real work in a user-visible flow.
- All code we write is Rust: backend, workers, web front end, desktop and Android apps, simulator and benchmarks.
- Runs on Rajiv's laptop with free, self-hosted engines.
- Every phase ends in a demo that works on its own.
- Research results are reproducible: seeded data, recorded hardware, scripts in the repo.

**Non-goals**
- Production scale or production hosting. It is a showcase that runs locally.
- Multi-machine clusters. Every engine runs as a single node.
- Real money. Razorpay runs in test mode only.
- A polished consumer brand or design system.

**Anti-goals (it fails if this happens, even when it technically works)**
- A database is added only so it can be ticked off, with no job a reviewer would accept. Every engine needs a "why not Postgres?" answer (section 6).
- Two databases both claim to own the same fact and drift apart.
- It only runs if every engine is up at once, which the laptop may not manage.
- Measured results and proposed claims get mixed up in the report.

## 3. Constraints

- **Language:** Rust (stable) for all application code. The exceptions are unavoidable and are not application code: SQL, CQL, Cypher and other query strings; configuration (Compose and CI YAML, TOML, Dockerfiles, `.env`); documentation.
- **Cost:** free only. Every engine is self-hosted in Docker. Docker Desktop is free for personal, education and small-business use.
- **Machine:** Windows 11, Docker Desktop on WSL2, RTX 3050 with 6 GB VRAM. RAM size is unknown, so the design assumes that **not every engine can run at once** (section 11).
- **Web:** works at 360 px wide, and every screen shows loading, empty and error states.
- **Access control:** enforced in the API on the server, never trusted from the client.
- **Payments:** the server sets prices and verifies Razorpay signatures. The client only displays the result.
- **Secrets:** kept in `.env` and referenced by variable name. `.env.example` is committed; `.env` is not.

## 4. Approaches considered

| Approach | What it is | Trade-off |
|---|---|---|
| **A. One API program with modules, plus worker programs, fed by an event log** (chosen) | One `api` binary written as modules (catalog, orders, payments, delivery and so on). Workers consume NATS events and update the derived databases. | One service to run and debug, which suits a solo builder. Still shows real distributed patterns: an outbox, event fan-out, rebuilding data by replaying events. |
| B. One microservice per database | Around 14 services, each owning one engine. | Looks impressive, but the overhead (ports, auth between services, deployment) is mostly plumbing, and the laptop pays for 14 more processes. |
| C. A separate mini app for each database | Fourteen small independent demos. | Easiest to build, but it never shows databases working together, and that is the hard and interesting part. |

**Chosen: A.** Rajiv approved the overall design ("ok now write the design doc") after seeing it. Approach A is the shape that design described.

## 5. People and main flows

- **Customer:** browses and searches, orders, pays, tracks the delivery, and sees what their friends order from (web or the customer Android app).
- **Shop staff:** manage the catalog and stock, accept orders, see dashboards, sell at the counter (the point-of-sale app, also called POS).
- **Rider:** gets assigned deliveries, streams GPS, marks pickup and delivery.
- **Admin:** reviews fraud flags, manages zones and shops. Admin is a platform-level flag on the user (Postgres), separate from the per-shop roles (owner, manager, staff).

Main flows:
1. **Order:** cart (Redis) → place order (Postgres) → pay (Razorpay test, then TigerBeetle) → assign rider (Redis GEO plus PostGIS) → track (QuestDB) → deliver → money settles (TigerBeetle).
2. **Find:** keyword search (Meilisearch) plus search by meaning (Qdrant).
3. **Watch:** live dashboard (RisingWave) and reports (ClickHouse).
4. **Protect:** a fraud-ring check (Neo4j) before a cash-on-delivery or high-value order.
5. **Offline:** counter sales and shared stock counts keep working with no internet (SQLite plus Automerge).
6. **Friends' picks:** friends found through friend requests or matched phone contacts; the home screen shows shops friends ordered from recently (Neo4j). Shops and dishes can be shared out to WhatsApp and Instagram.

## 6. Database ownership: one owner for each fact

The core rule: **every fact has exactly one owner.** The owner is the only engine that is ever written first. Every other engine holds a projection, rebuilt from the event log.

| # | Type | Engine | Owns / does | Why not just Postgres | Rust crate |
|---|---|---|---|---|---|
| 1 | Relational + geospatial | PostgreSQL + PostGIS | **Owner:** users (email, display name, platform-admin flag), verified phone numbers, shops, staff roles, delivery zones (polygons), orders, order lines, inventory counts, friend requests and friendships, privacy settings, the outbox table | It *is* the default; everything else must justify itself against it | `sqlx` (+ `geo-types`) |
| 2 | Key-value | Redis | Sessions, carts, rate limits, idempotency keys, latest rider position (GEO commands), short-lived caches | Reads under a millisecond and expiry built in; GEO lookups for "nearest free rider" | `redis` |
| 3 | Wide-column | Apache Cassandra | Per-user activity feed and notification inbox (partition = user, rows sorted newest first) | Write-heavy and endlessly growing per user; Postgres tables bloat and need partitioning by hand | `scylla` |
| 4 | Document | MongoDB | **Owner:** product content, i.e. title, description, images list, price and attributes that differ by shop type (flowers ≠ tiffin ≠ phones) | Schemas that vary by product without a stack of columns or nested JSONB everywhere | `mongodb` |
| 5 | Graph | Neo4j | Fraud graph: customer, phone, device, address, payment fingerprint. Social graph: friendships and "friend ordered from shop" links for friends' picks. Plus "bought together" links | Queries several hops deep ("which accounts share a device with someone who shares an address with a flagged account"; "shops my friends and their friends ordered from this fortnight") | `neo4rs` |
| 6 | Time-series | QuestDB | **Owner:** rider GPS pings; simulated fridge-temperature sensors for food shops | Very high-rate timestamped inserts plus time-bucketed queries | `questdb-rs` |
| 7 | Columnar analytics | ClickHouse | Order, view and delivery facts for reports (sales by hour, by zone, by product) | Aggregates over millions of rows in milliseconds | `clickhouse` |
| 8 | Full-text search | Meilisearch | Product search index with typo tolerance and Hinglish synonyms ("gulab" = "rose") | Relevance, typos and synonyms out of the box | `meilisearch-sdk` |
| 9 | Vector | Qdrant | Product embeddings for search by meaning and "similar items" | Purpose-built nearest-neighbour search with filters | `qdrant-client` |
| 10 | Object store | Garage (S3-compatible) | **Owner:** product images, invoice PDFs, event-log archives, backups, research datasets | Files don't belong in databases | `object_store` (S3 feature) |
| 11 | Event log | NATS JetStream | **Owner of history:** every domain event, durable and replayable | Built-in fan-out to many consumers with replay; a Postgres table can't push | `async-nats` |
| 12 | Streaming SQL | RisingWave | Live materialised views: late orders by zone, demand per zone every 5 minutes, riders free vs busy | Views update as events arrive, with no polling or batch jobs | `sqlx` (Postgres wire protocol) |
| 13 | Ledger | TigerBeetle | **Owner:** all money balances: customer payments, shop payables, rider earnings, platform commission | Double-entry with two-phase (pending → post/void) transfers that can't drift | see risk R1 |
| 14 | Local-first / merging | Automerge | Shared stock-count sheet edited on several counters offline, merged without conflicts | Merges offline concurrent edits, which Postgres can't do | `automerge` |
| — | Embedded relational (device only) | SQLite | Offline sales queue in the POS app; GPS buffer in the rider app; cached shops and cart in the customer app | Needs a database on the device; this is a deployment need, not an extra type | `rusqlite` |

Price safety: the customer never sends a price. At checkout, the orders module reads the current price from MongoDB and copies it into the order line in Postgres. From then on, the Postgres copy is what gets charged.

## 7. How data moves

### 7.1 Outbox → NATS → projectors
1. A module writes its own change **and** an `outbox` row in one Postgres transaction.
2. The `relay` worker reads unsent outbox rows in order, publishes each one to NATS JetStream on the subject `mandi.<aggregate>.<event>` (for example `mandi.order.placed`), and marks it sent.
3. Each projector is a durable JetStream consumer: `search`, `vector`, `analytics`, `graph`, `feed`. It writes to its engine and acknowledges only after the write succeeds.
4. Projectors are **idempotent**: every write is an upsert keyed by the event id or the entity id, so replays are safe.
5. **Rebuild:** delete a projection, reset its consumer to the start of the stream, replay. An integration test proves this for every projector.

Owners that are not Postgres (MongoDB for products, QuestDB for GPS) publish to NATS directly after their write succeeds. That is at-least-once delivery, so consumers must be idempotent. Product edits are rare and GPS is high-volume and lossy-tolerant, so the outbox guarantee is not needed there. **Builder's call:** if a product event goes missing during development, add a Mongo-side outbox collection.

Event envelope (serde JSON):
```rust
struct Event<T> {
    id: Uuid,            // UUID v7, time-ordered
    kind: String,        // "order.placed" (String, not &'static str, so events can be deserialised)
    version: u16,        // payload schema version
    occurred_at: DateTime<Utc>,
    aggregate_id: Uuid,
    payload: T,
}
```
Payload changes get a new `version`; projectors handle every version they have seen.

### 7.2 Order and payment
1. Cart lives in Redis (expires after 24 h).
2. Place order: in one Postgres transaction, check stock with a conditional update (`UPDATE inventory SET qty = qty - $n WHERE qty >= $n`), insert the order with prices copied from MongoDB, insert the outbox event. Status: `awaiting_payment`.
3. The API creates a **Razorpay Payment Link** (test mode) over REST with `reqwest`, with an expiry 30 minutes out to match the stock hold in step 7. The customer pays on Razorpay's hosted page, so we never ship JavaScript of our own.
4. **Confirming payment on a laptop:** Razorpay's servers can't reach `localhost`, so a webhook alone would never arrive.
   - **Primary:** the payment link's `callback_url` brings the customer's browser back to `/payments/razorpay/callback`. The browser *can* reach localhost. The API verifies the HMAC-SHA256 signature in the redirect (`hmac` + `sha2`, secret `RAZORPAY_KEY_SECRET`) and rejects anything that doesn't match.
   - **Backup:** a webhook at `/webhooks/razorpay`, verified with `RAZORPAY_WEBHOOK_SECRET`. It is reached through a free Cloudflare quick tunnel (`cloudflared tunnel --url`) only when testing webhooks.
   - Both paths use the same Redis idempotency key (the Razorpay payment id), so a payment is processed once whichever arrives first.
   - **Trust the money, not only the message (added 2026-12-15).** Besides the signature, the API asks Razorpay whether the payment was captured and for how much. Every minute it also asks about unpaid orders, so a customer who pays and closes the tab is still recorded.
   - **Refunds are queued in Postgres** with the cancellation and retried until Razorpay confirms them.
   - **A payment for an order already cancelled or expired** is refunded through Razorpay's refund API (test mode), never silently kept.
5. When payment is confirmed: create **pending** TigerBeetle transfers (Razorpay clearing → shop payable, → platform commission, → rider earnings). Order status: `paid`.
6. When the order is delivered, **post** the pending transfers. When it is cancelled, **void** them and restock.
7. A timeout releases stock for orders still `awaiting_payment` after 30 minutes.

### 7.3 Delivery
- Riders send GPS every few seconds. The API writes it to QuestDB (history) and Redis GEO (latest position only).
- Assignment: find free riders within the order's zone (PostGIS `ST_Contains` on the zone, then Redis `GEOSEARCH` by distance), and offer the order to the nearest one.
- Customer tracking reads the latest position from Redis and the route so far from QuestDB.
- **Proof (added 2026-12-15).** A pickup needs the rider's recent GPS within 300 m of the shop. A delivery, by a rider or the shop, needs the 4-digit code only the customer can see; five wrong tries lock it for 15 minutes. A rider silent for 5 minutes before pickup loses the order.

### 7.4 Search
- Projectors index each product into Meilisearch (words) and Qdrant (meaning).
- Embeddings are computed in Rust with `candle` running a small multilingual sentence model on the CPU (for example `paraphrase-multilingual-MiniLM-L12-v2`), because shop and customer text mixes Hindi, Marathi and English. **Builder's call:** the exact model, once tested on Hinglish queries.
- The search endpoint runs both queries and merges them with reciprocal rank fusion.

### 7.5 Analytics and live views
- The analytics projector writes event facts to ClickHouse for the reports pages.
- RisingWave consumes the same NATS subjects and keeps live views. The dashboard reads them over the Postgres protocol. **To verify early (risk R2):** RisingWave's NATS JetStream source on the chosen version.

### 7.6 Fraud
- The graph projector adds `(:Customer)-[:USED]->(:Device|:Phone|:Address|:PaymentFingerprint)` links.
- Before confirming a cash-on-delivery or high-value order, the API asks Neo4j for flagged accounts within 3 hops. If it finds a match, the order is held for admin review instead of being rejected automatically.

### 7.7 Friends' picks and sharing

**Who is a friend.** Postgres owns friendships. Two people become friends only when one sends a request and the other accepts it. Requests can come from:
- entering a friend's exact email or verified phone number. The API always answers "request sent", whether or not an account exists, so this can't be used to discover who uses Mandi;
- **contact matching** in the customer Android app (below), which only *suggests* people; a suggestion becomes a friendship only after a request and an acceptance.

**Contact matching** (customer app only, opt-in):
1. The app explains what happens and asks for Android's contacts permission. "No" leaves everything else working.
2. On the phone, each contact number is normalised to `+91XXXXXXXXXX` and hashed with SHA-256. Raw numbers never leave the phone.
3. The app sends the hashes to `POST /friends/match`. The server compares them in memory against the hashes of **verified, discoverable** user phone numbers and returns the matched users' display names. The uploaded list is **never stored or logged**, because 10-digit numbers are few enough that their hashes could be reversed.
4. A phone number counts for matching only after it is verified (risk R7), so nobody can claim someone else's number.
5. **Discoverable by phone** is a separate yes/no asked when the user verifies their number, and it is off unless they say yes. People who say no are never returned by matching.
6. **Limits, so matching can't be used to test every number in India:** at most 2,000 hashes per request and 3 requests per user per day (Redis counters). Going over returns 429.

**Privacy rules** (these are product rules, not settings to weaken later):
- "Share my orders with friends" is **off by default** and stored in Postgres.
- Friends see only the shop name and when, never the items, the amount or the address.
- Only orders delivered **while sharing is on** count. `order.delivered` carries a snapshot `share_with_friends: bool` taken at delivery time; switching sharing on never exposes older orders.
- Turning sharing off deletes that customer's `ORDERED_FROM` edges. Unfriending deletes the `FRIEND` edge. Deleting the account (`user.deleted`) removes the customer node and all its edges. All three go through the normal event flow.
- Consent and its timestamp are recorded, as India's DPDP Act 2023 requires.

**Recommendations.** The graph projector keeps `(:Customer)-[:FRIEND]-(:Customer)` and, for customers who share, `(:Customer)-[:ORDERED_FROM {at}]->(:Shop)`. The home screen asks Neo4j for shops ordered from by friends (1 hop) in the last 14 days. Results are ranked by the number of distinct friends, then by recency, and limited to shops that deliver to the customer's zone (zone check via PostGIS). Example card: "Priya and 2 other friends ordered from Aahar Kitchen this week."

When there are fewer than 3 friend results, it adds **friends of friends (2 hops)**. These people are not the customer's friends, so their cards are **anonymous**: "Popular in your circle". They never carry a name, and a shop is only shown when at least 3 different people in the circle ordered there, so nobody can be singled out.

Events: `friend.requested`, `friend.accepted`, `friend.removed`, `privacy.share_orders_changed`, `user.deleted`, plus the existing `order.delivered` (only delivered orders count).

**Sharing out.**
- **WhatsApp:** a "Share" button opens `https://wa.me/?text=<shop or invite link>` on web; on Android it goes through the system share sheet. It's free and needs no WhatsApp API account.
- **Instagram:** shared through the Android share sheet (Stories or Direct). Instagram's API gives apps no access to a person's followers, so Instagram is **never** used to find friends.
- **Not in scope:** WhatsApp Business API order alerts. Meta charges per message for some message types, which breaks the free-only rule. Revisit only if that cost is accepted.

**As built (2026-12-16, Phase 5b).**
- The customer app shows Mandi's web pages in a Tauri shell instead of having screens of its own.
- Orders by people who share travel as their own event, `social.ordered`, written only while they are sharing, instead of a flag on `order.delivered`. The others are `social.befriended`, `social.unfriended` and `social.sharing`. They go to a `social` projector, apart from the fraud graph.
- Names and sharing are checked in Postgres before anything is shown, so a change takes effect even when the graph is behind.
- `user.deleted` is not built: Mandi has no account deletion yet. It is needed before real users.

### 7.8 Offline
- **POS app:** sales are written to SQLite with a client-generated UUID and synced to `/pos/sync` when online. The UUID doubles as the idempotency key, so a resend never creates a duplicate sale. The stock-count sheet is an Automerge document. Counters exchange changes through `/pos/stockcount/sync` (WebSocket), and the server keeps the merged document in Garage.
- **Rider app:** GPS pings are buffered in SQLite and uploaded in a batch when the signal comes back.

**As built (2026-12-17, Phase 7).**
- Sales go to `POST /shops/{id}/pos/sales` and counts to `POST /shops/{id}/pos/count`, plain HTTP every few seconds instead of a WebSocket. A count is a few KB and merging it twice is harmless, so a permanent connection would add only ways to fail.
- The count is one flat map, product and counter → quantity and time. With a map per product, two counters adding the same product offline would lose one counter's number: Automerge keeps only one of two maps created at the same key.
- Postgres still owns stock. Finishing a count sets it to what was counted, minus unshipped online orders and counter sales made since. `inventory.counted_at` stops a late-arriving sale from before the count being taken off twice.
- Counter sales never enter TigerBeetle: the shop is paid directly, so Mandi owes nobody anything.
- Counter times follow the API's clock, because shop computers' clocks are often wrong.

**As built (2026-12-16, Phase 5a).** Mandi has no cash on delivery and no phone numbers yet. Accounts are linked by delivery address, browser and UPI id, and an order is checked when the customer's spending reaches ₹2,000 in 24 hours. It is held before payment, so a rejection needs no refund. Search puts common Hinglish words into English before asking the model: on 12 unseen Hinglish searches of ours, the right product came first 10 times instead of once.

### 7.9 Inbox and timeline

**As built (2026-12-16, Phase 6).**
- Notices are copied to each person told. Friends' orders are not: each sharer's are stored once, under their own id, and a timeline is put together when it is read. Stopping then deletes one partition, and there are no copies in other people's feeds.
- Sharing again doesn't bring old orders back: only those after the latest yes are shown, even before the projector has deleted the rest.
- What someone has read is in Postgres (`users.inbox_seen_at`), because a rebuild from the event log couldn't restore it.
- One new event, `social.asked`. Nobody is told about a flag or why an order was held.
- Cassandra needs 1.5 GB with a 512 MB heap; at 1 GB it was killed while starting.

## 8. Code layout (Cargo workspace)

```
Database/                     (repo root; the project is named "mandi")
  Cargo.toml                  workspace
  crates/
    domain/                   types, events, validation, no I/O
    adapters/                 one module per engine, behind small traits
    auth/                     argon2 hashing, sessions, role checks
    ui/                       Leptos components shared by web and customer (added when customer starts)
  apps/
    api/                      axum: REST + WebSocket + webhooks
    relay/                    outbox → NATS
    projector/                NATS → search, vector, analytics, graph, feed
    simulator/                seeded fake shops, customers, orders, GPS, sensors
    bench/                    research experiments (section 10)
    web/                      Leptos: customer, shop and admin web app
    pos/                      Tauri 2 + Leptos desktop app (Windows)
    rider/                    Tauri 2 + Leptos Android app
    customer/                 Tauri 2 + Leptos Android app: browse, order, track, friends, contact matching, share
  deploy/
    compose.yaml              every engine, grouped by profile
    init/                     schema files per engine (SQL, CQL, Cypher, …)
  docs/
```

- **Web stack:** Leptos (Rust compiled to WebAssembly), so even the front end is Rust. The `api` binary also serves the built web files, so the website and the API share one origin: cookies just work and no cross-origin (CORS) setup is needed.
- **Maps:** a tiled map library would mean JavaScript. Phase 1 draws zones and rider dots as SVG generated in Leptos. **Builder's call:** revisit tiled maps later.
- **Auth:** email + password hashed with argon2, sessions stored in Redis. The **user** always comes from the session. For a shop-scoped request, the **role** is looked up in Postgres for that user and the shop named in the URL; a request body can never supply either. Being a non-member gets 404, so shop IDs leak nothing.
- **How each client sends the session:** the website uses an HttpOnly cookie. The Tauri apps (POS, rider, customer) run on a different origin, where that cookie isn't sent, so they send the same session token as `Authorization: Bearer <token>` and keep it in the app's private storage. The API accepts either form.

## 9. Testing

- `domain`: unit tests, written test-first.
- `adapters`: integration tests against the real engines running in Compose. For Postgres, `#[sqlx::test]` gives every test its own fresh database. (Chosen over `testcontainers`: same real engines, simpler on Windows.)
- One end-to-end test per phase that runs the phase's demo flow against Compose.
- Projector rebuild test (section 7.1) for every projector.
- Payment webhook tests: valid signature, bad signature, replayed webhook.
- Continuous checks: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`.

## 10. Research layer

Each experiment runs the same job on the specialist engine and on plain PostgreSQL (with the matching extension where one exists), using data from the seeded `simulator`.

| ID | Question | Specialist vs Postgres | Metric |
|---|---|---|---|
| E1 | Product catalog with varying attributes | MongoDB vs JSONB | write/read latency, query complexity |
| E2 | Typo-tolerant Hinglish search | Meilisearch vs `tsvector` | relevance on a labelled query set, p95 latency |
| E3 | Search by meaning | Qdrant vs pgvector | recall@10, p95 latency |
| E4 | Sales reports | ClickHouse vs Postgres | query time at 1M / 10M / 50M rows |
| E5 | GPS ingest | QuestDB vs Postgres | rows per second, storage size |
| E6 | 3-hop fraud query | Neo4j vs recursive CTE | latency as the graph grows |
| E7 | Activity feed writes | Cassandra vs Postgres | sustained writes per second |
| E8 | Hot reads | Redis vs Postgres | p50/p99 read latency |
| E9 | Money transfers | TigerBeetle vs double-entry tables | transfers per second, correctness under concurrency |
| E10 | Friends' picks (1 and 2 hops) | Neo4j vs recursive CTE | latency as friend count and order history grow |

Method: fixed seeds, the same dataset for both sides, warm-up runs discarded, at least 3 measured runs with the median reported, and the laptop's hardware and engine versions recorded next to every result. The report keeps **Measured** (numbers from these runs) apart from **Claimed** (vendor or paper statements, each with a source). Nothing has been measured yet.

## 11. Running it on the laptop

- One `deploy/compose.yaml` with profiles: `core` (Postgres+PostGIS+pgvector, Redis, NATS) plus one profile per phase. Example: `docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog up -d --wait`.
- Each engine runs as a single node with small memory limits set in Compose (Cassandra with its Java heap capped through `MAX_HEAP_SIZE`).
- Every demo runs with only its own phase's profile switched on. **Nothing requires all 14 engines at once.** A full run is a stretch goal once `docker stats` shows what fits.
- Postgres needs PostGIS and pgvector in one image. **Builder's call:** extend `postgis/postgis` with pgvector in a small Dockerfile.
- Engine-specific setup to expect: Garage needs a one-time cluster layout (`garage layout assign` / `apply`) before buckets can be created. TigerBeetle needs a one-time `format` of its data file, plus the Docker setting in risk R1.

## 12. Phases (each ends in a working demo)

| Phase | Adds | Demo |
|---|---|---|
| 0 Skeleton | workspace, Compose `core`, auth, CI | sign up, create a shop, staff roles enforced |
| 1 Catalog | MongoDB, Garage, Meilisearch, the Leptos web app | add products with photos; search "gulab" and find roses, on a 360 px-wide screen |
| 2 Orders & money | outbox, relay, NATS, TigerBeetle, Razorpay test | order, pay, see ledger balances; cancel voids the payment |
| 3 Delivery | QuestDB, Redis GEO, PostGIS zones, rider app | simulated riders move, nearest one gets assigned, customer tracks |
| 4 Insight | ClickHouse, RisingWave | shop dashboard: live late orders and reports |
| 5a Intelligence | Qdrant, Neo4j (fraud) | "birthday gift under ₹500" works; a simulated fraud ring gets held |
| 5b Social | customer Android app, friends, contact matching, friends' picks, sharing (Neo4j social graph) | on the phone, contacts suggest two friends, they accept, and their delivered orders appear as friends' picks; a shop is shared to WhatsApp |
| 6 Feeds | Cassandra | notification inbox and activity feed |
| 7 Offline | POS app with SQLite + Automerge | two counters offline, edit stock, reconnect, merged |
| 8 Research | bench + report | E1–E10 results with charts |

## 13. Risks and things to verify first

- **R1, TigerBeetle from Rust and in Docker:** confirm there is a usable Rust client for the TigerBeetle version we run. If there isn't, use the community client, and record that choice in this document before Phase 2. TigerBeetle uses Linux `io_uring`, which Docker's default security profile blocks, so its Compose service needs `security_opt: ["seccomp=unconfined"]`. Check this on Docker Desktop (WSL2) in the Phase 2 spike. **Resolved 2026-12-15:** the official crate `tigerbeetle` 0.18.1 (pinned `=0.18.1`, matching the `ghcr.io/tigerbeetle/tigerbeetle:0.18.1` image) ships a Windows build; a pending → posted transfer from Windows against the container worked, with `seccomp=unconfined`, using about 640 MB at `--cache-grid=256MiB`.
- **R2, RisingWave NATS source:** confirm the JetStream connector on the chosen version. If it is missing, the projector forwards events into a RisingWave table instead. **Resolved 2026-12-15:** RisingWave v3.1.2 reads our JetStream events directly (history, live updates, a re-sent event kept once, and after a restart). It needs a small-data config to start in under 2 GB; see the Phase 4 plan.
- **R3, licences:** Cassandra is Apache 2.0. ScyllaDB, its faster C++ rewrite, was not chosen because it moved to a source-available licence in late 2024; it stays a drop-in swap later through the same `scylla` driver. Garage (AGPL), MongoDB (SSPL), Neo4j Community (GPLv3) and Redis 8 (AGPL) are all fine for self-hosted, non-resold use.
- **R4, laptop memory:** handled by the profiles in section 11.
- **R5, Tauri Android build on Windows:** needs the Android SDK and NDK. Spike this before Phase 3. **Resolved 2026-12-15:** the Phase 3 rider app builds as an APK on Windows with Tauri 2.13.1, NDK 28.2 and JDK 23. GPS uses the official `tauri-plugin-geolocation`, which contains Kotlin; we write none.
- **R6, reading contacts stays Rust (no Kotlin):** Android's contacts API lives on the Java side of Android, and Tauri mobile plugins are normally written in Kotlin. Mandi does not use Kotlin. Rust calls the Java APIs directly through the `jni` crate: `checkSelfPermission` / `requestPermissions` on the activity, then `ContentResolver.query` on `ContactsContract.CommonDataKinds.Phone`. The permission result comes back to the activity, which Rust can't override, so the app re-checks `checkSelfPermission` when it resumes instead of waiting for a callback. Spike with R5. **Resolved 2026-12-16:** works on an Android 17 emulator. The app watches `hasWindowFocus` to know when the question has been answered.
- **R7, free phone verification:** contact matching needs verified phone numbers, and SMS one-time codes usually cost money. Before Phase 5b, find a free option that fits; until one exists, phones stay unverified and contact matching stays off (friend requests by email still work). **Resolved 2026-12-16:** a Telegram bot. Telegram sends the number an account is registered with, which costs nothing; the bot answers with a code to type into Mandi.

## 14. Calls made in this document (Rajiv to check)

1. One API program with modules plus workers (approach A), not microservices.
2. Postgres owns inventory (YugabyteDB was dropped as a duplicate of Postgres).
3. Razorpay Payment Links, hosted by Razorpay, so the front end stays JavaScript-free.
4. Leptos for web; Tauri 2 for the POS (Windows) and rider (Android) apps.
5. SVG maps instead of a tiled map in the early phases.
6. A multilingual embedding model on the CPU via `candle`.
7. Nothing needs every engine running at once; each phase runs on its own profile.
8. Suspected fraud holds the order for review instead of rejecting it.
9. Apache Cassandra for wide-column, not ScyllaDB: a fully open licence and the name recruiters know. It costs more memory (Java), which the heap cap handles.
10. A customer Android app (Tauri 2 + Leptos) in Phase 5b, sharing UI components with the web app (Rajiv asked for the app; the shape is my call).
11. Contact matches are suggestions only; friendship always needs a request and an acceptance.
12. Order sharing with friends is off by default and shows only the shop name and the time.
13. WhatsApp and Instagram are used only for sharing out; WhatsApp Business alerts stay out because they cost money.
14. No Kotlin anywhere: Android-only APIs (contacts, permissions) are called from Rust through `jni`.
15. Razorpay payment is confirmed through the browser redirect's signed callback (works on localhost); the webhook is a backup reached through a free Cloudflare tunnel.
16. Friends-of-friends picks are anonymous, and a shop appears only when at least 3 different people ordered there; matching by phone requires opting in to being discoverable.
17. The API serves the web app from the same origin; the Tauri apps send the session as a Bearer token.
18. Phase 5 is split into 5a (search by meaning, fraud) and 5b (customer app, social) so each demo stays a manageable size.
