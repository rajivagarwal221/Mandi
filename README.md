# Mandi

A commerce and delivery platform for Mumbai's neighbourhood shops, written in Rust, built to show when each of 14 database types is the right tool and to measure each against plain PostgreSQL. Design: [docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md](docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md).

**Status: Phase 4 (insight).** Phase 0: sign-up, shops and staff roles on PostgreSQL, Redis and NATS. Phase 1: catalog in MongoDB, photos in Garage, search in Meilisearch. Phase 2: carts, orders, Razorpay test payments and a TigerBeetle ledger. Phase 3: delivery zones, rider dispatch, live tracking on QuestDB and Redis, and a rider Android app. Phase 4: late orders live on RisingWave and sales reports on ClickHouse.

## Prerequisites

- Rust (stable, 1.88 or newer) from https://rustup.rs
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

Ports used: Postgres `5433` and Redis `6380` (not 5432 and 6379, to avoid clashing with other local containers), NATS `4222` and `8222`, TigerBeetle `3001`, QuestDB `9000`, ClickHouse `8123`, RisingWave `4566`.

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
| `crates/ui` | Screen pieces shared by the web and rider apps (map, prices). |
| `apps/api` | The axum HTTP API; also serves the web app. |
| `apps/web` | The Leptos web app (WebAssembly). |
| `apps/projector` | Keeps search and the sales reports in step with events from NATS. |
| `apps/relay` | Publishes order events from the Postgres outbox to NATS. |
| `apps/simulator` | Adds delivery zones, pretend riders and made-up sales for demos. |
| `apps/rider` | The rider Android app (Tauri). Built separately; see its README. |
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
