# Mandi

A commerce and delivery platform for Mumbai's neighbourhood shops, written in Rust, built to show when each of 14 database types is the right tool and to measure each against plain PostgreSQL. Design: [docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md](docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md).

**Status: Phase 7 (offline).** Phase 0: sign-up, shops and staff roles on PostgreSQL, Redis and NATS. Phase 1: catalog in MongoDB, photos in Garage, search in Meilisearch. Phase 2: carts, orders, Razorpay test payments and a TigerBeetle ledger. Phase 3: delivery zones, rider dispatch, live tracking on QuestDB and Redis, and a rider Android app. Phase 4: late orders live on RisingWave and sales reports on ClickHouse. Phase 5a: search by meaning on Qdrant, and fraud checks on Neo4j. Phase 5b: friends and what they order, and a customer Android app. Phase 6: an inbox and a timeline of friends' orders on Cassandra. Phase 7: a counter app for Windows that sells and counts stock offline, on SQLite and Automerge.

## Prerequisites

- Rust (stable, 1.94 or newer) from https://rustup.rs
- Docker Desktop

## Run it

```powershell
Copy-Item .env.example .env
```

Edit `.env` and replace `change-me` (in both `POSTGRES_PASSWORD` and `DATABASE_URL`) with a password made of letters and digits.

```powershell
docker compose -f deploy/compose.yaml --env-file .env --profile core up -d --wait
```

```powershell
cargo run -p api
```

The API listens on `http://127.0.0.1:8080`. Try `GET /health`, or follow the walkthrough in [docs/demo/phase-0.md](docs/demo/phase-0.md).

Ports used: Postgres `5433` and Redis `6380` (not 5432 and 6379, to avoid clashing with other local containers), NATS `4222` and `8222`, TigerBeetle `3001`, QuestDB `9000`, ClickHouse `8123`, RisingWave `4566`, Qdrant `6333` and `6334`, Neo4j `7687`, Cassandra `9042`.

## Test it

The tests use the real engines from Docker, so start them first and load `.env` into the shell.

Git Bash:

```bash
set -a; source .env; set +a
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

PowerShell:

```powershell
Get-Content .env | ForEach-Object { if ($_ -match '^\s*([A-Z_]+)=(.*)$') { Set-Item "env:$($matches[1])" $matches[2] } }
```

```powershell
cargo test --workspace
```

## Layout

| Path | What it is |
|---|---|
| `crates/domain` | Validated types (email, password, shop name) and the role permission rules. No I/O. |
| `crates/adapters` | Postgres schema (`migrations/`) and data access. |
| `crates/auth` | Argon2 password hashing, Redis sessions, login rate limiting. |
| `crates/rider-core` | The rider app's logic: API calls and the offline GPS buffer. |
| `crates/pos-core` | The counter app's logic: offline sales and counts in SQLite, and syncing. |
| `crates/stockcount` | A stock count several counters can edit offline and merge (Automerge). |
| `crates/embed` | Runs the language model that turns text into meaning. |
| `crates/ui` | Screen pieces shared by the web, rider and counter apps (map, prices). |
| `apps/api` | The axum HTTP API; also serves the web app. |
| `apps/web` | The Leptos web app (WebAssembly). |
| `apps/projector` | Keeps search, reports, meanings, the fraud graph, friends' picks and inboxes in step with events from NATS. |
| `apps/relay` | Publishes order events from the Postgres outbox to NATS. |
| `apps/simulator` | Adds delivery zones, pretend riders and made-up sales for demos. |
| `apps/rider` | The rider Android app (Tauri). Built separately; see its README. |
| `apps/customer` | The customer Android app (Tauri): Mandi's web pages plus contacts and sharing. Built separately; see its README. |
| `apps/pos` | The counter app for Windows (Tauri). Built separately; see its README. |
| `deploy/` | Docker Compose profiles and the Postgres image. |

## Phase 1: catalog

Products live in MongoDB, photos in Garage, and search in Meilisearch, kept in step by the `projector` over NATS. Start with both compose profiles (`core` and `catalog`), run `deploy/garage/setup.sh` once, and build the web app with `trunk build --release` in `apps/web`. See [docs/demo/phase-1.md](docs/demo/phase-1.md).

## Phase 2: orders and money

Customers fill a cart (Redis), check out (stock and the order are one Postgres transaction) and pay on a Razorpay **test-mode** Payment Link. Paying holds the money in TigerBeetle: the shop's share, Mandi's 10% commission and the ₹30 delivery fee. Delivery settles it; cancelling releases it and refunds the payment. Order events go to NATS through the `relay`.

Start the `money` profile too (`--profile core --profile catalog --profile money`), and put your Razorpay test keys in `.env` as `RAZORPAY_KEY_ID` (must start `rzp_test_`), `RAZORPAY_KEY_SECRET` and, for webhooks, `RAZORPAY_WEBHOOK_SECRET`. Without keys the API still runs and payment routes answer 503. See [docs/demo/phase-2.md](docs/demo/phase-2.md).

## Phase 3: delivery

Each paid order is offered to the nearest free rider in its delivery zone. Zones are PostGIS polygons; riders' latest positions are in Redis and their GPS history in QuestDB, which deletes it after 30 days. The customer watches the rider on a map until the order arrives, and delivering it pays the rider ₹30 from the rider pool in TigerBeetle.

Start the `delivery` profile as well as the others, then follow [docs/demo/phase-3.md](docs/demo/phase-3.md). Without it, orders are still dispatched, but GPS uploads answer 503. The full set of engines uses about 3 GB of memory in Docker.

## Phase 4: insight

A shop's page shows the orders running late right now (not delivered 45 minutes after payment) and its sales by hour, area and product. Mandi's admins get demand, late orders and free riders per area at `/admin`.

RisingWave reads events straight from NATS and keeps the live views up to date. The `analytics` projector writes delivered orders to ClickHouse for the reports. Neither knows who the customer is or where they live, and both can be rebuilt from the event log.

Start the `insight` profile as well, and run the `relay` and `projector analytics` alongside the API. See [docs/demo/phase-4.md](docs/demo/phase-4.md). Without it, only these pages are off.

## Phase 5a: intelligence

**Search by meaning.** "birthday gift under ₹500" finds teddies and mugs, in English, Hindi or Hinglish. A small language model runs on your own processor, Qdrant finds the closest products, and the results are merged with the keyword search. When nothing matches the words, the page says the results are only close in meaning.

**Fraud checks.** Accounts are linked when they share a delivery address, a browser or a UPI id. If someone within three links of a flagged account spends ₹2,000 or more in a day, the order is held before payment until a Mandi admin approves it at `/admin`. Neo4j only ever sees keyed hashes, never an address or a device id.

Get the model once with `bash deploy/models/get.sh` (480 MB, free), fill in the Phase 5a lines of `.env`, start the `intelligence` profile, and run `projector vector`, `projector graph` and `relay` alongside the API. See [docs/demo/phase-5a.md](docs/demo/phase-5a.md). Without the profile, search goes by words and orders aren't checked.

## Phase 5b: friends

People add friends by email, or from their phone's contacts in the Android app. Friends who choose to share show up on the home page as "Priya and 2 other friends ordered here lately". A shop can be shared to WhatsApp, or through Android's share sheet.

What keeps it private:

- Contacts' names and numbers never leave the phone. Mandi gets a hash of each number, compares it with people who agreed to be found, and neither stores nor logs it.
- Sharing orders and being found by number are both off until you say yes, and every answer is recorded.
- Friends see the shop and when, never the items, the amount or the address. Switching sharing off hides everything at once.
- People who aren't friends are never named, and only counted when at least three ordered.

Run `projector social` alongside the API and `relay`, with the `intelligence` profile for Neo4j. Verifying phone numbers needs a free Telegram bot. See [docs/demo/phase-5b.md](docs/demo/phase-5b.md).

## Phase 6: inbox and timeline

Everyone has an inbox with an unread count. Customers hear when a held order is approved, is on its way, is delivered, is cancelled or runs out of time. Everyone who works at a shop hears about paid orders. Friend requests arrive there too. A second list shows where friends who share have ordered.

The `feed` projector writes both to Cassandra, one partition per person with the newest first, and entries delete themselves after 90 days. Cassandra holds ids only: names, what has been read, and who may see what come from Postgres when the page is shown. A friend's orders are stored once, under the friend, so when they stop sharing there are no copies to chase.

Start the `feeds` profile and run `projector feed` alongside the API and `relay`. See [docs/demo/phase-6.md](docs/demo/phase-6.md). Without it, only the inbox is off.

## Phase 7: the counter app

A Windows app for the shop's counter. It sells and counts stock with no internet, and catches up by itself when the connection returns. Mandi's copy of prices and stock, every sale and the count are kept in a SQLite file on that computer.

- **Sales** get their id at the counter, so sending one twice records it once. The goods have already left, so a sale is never refused for lack of stock: stock stops at zero and the app says what came up short.
- **Counts** are an Automerge document. Every counter can count at once, even offline, and Mandi adds them up. Finishing sets the stock in Postgres to what was counted, minus what online orders have reserved and what was sold since.

The shop's page on the website shows counter sales too. It needs only the `core` and `catalog` profiles. See [apps/pos/README.md](apps/pos/README.md) and [docs/demo/phase-7.md](docs/demo/phase-7.md).

All thirteen engines together need more memory than a 16 GB laptop has to spare. Each demo lists the few it needs; CI runs them all.
