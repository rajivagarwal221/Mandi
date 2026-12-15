# Mandi Phase 2 (Orders & money) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A customer orders from a shop, pays on Razorpay's test page, and the shop sees the money as pending in TigerBeetle; delivering posts it, cancelling voids it (and refunds).

**Architecture:** Postgres owns inventory, orders and order lines, and an `outbox` table written in the same transaction; the new `relay` binary publishes outbox rows to NATS JetStream in order (`Nats-Msg-Id` = event id, so a re-send after a crash is de-duplicated). Carts live in Redis (24 h). Checkout copies prices from MongoDB, reserves stock with a conditional `UPDATE`, and creates a Razorpay Payment Link (test mode, 30 min expiry). The browser's signed callback (primary) or the signed webhook (backup) confirms payment: the API first creates the **pending** TigerBeetle transfers (deterministic ids, so retries are no-ops), then moves the order `awaiting_payment → paid` with a conditional update. Deliver = post, cancel = void + restock + refund. A sweeper in the API expires unpaid orders after 30 min and restocks.

**Tech Stack:** tigerbeetle `=0.18.1` (image `ghcr.io/tigerbeetle/tigerbeetle:0.18.1`), reqwest (rustls, json), hmac 0.12 + sha2 0.10, hex, redis (same version as `auth`), uuid `v5`.

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (§6, §7.1, §7.2, §9, §12 row "2 Orders & money", R1).

## Global Constraints

- All application code is Rust. Free tiers only: Razorpay **test mode** keys, no live keys anywhere.
- Secrets only in `.env` by name: `RAZORPAY_KEY_ID`, `RAZORPAY_KEY_SECRET`, `RAZORPAY_WEBHOOK_SECRET`; `.env.example` holds placeholders.
- The customer never sends a price: order lines copy `price_paise` from MongoDB at checkout.
- Money is integer paise everywhere (`i64` in Postgres/JSON, `u128` in TigerBeetle). Ledger `1` = INR paise.
- Every fact has one owner: Postgres (orders, stock, outbox), TigerBeetle (balances), Redis (carts). NATS gets order events only through the outbox.
- Payment confirmation is idempotent: callback, webhook and replays of either process a payment once.
- The API still starts without the `money` profile; money routes answer 503 `money_unavailable`. Non-members/other customers get 404.
- Web: 360 px, loading/empty/error states. fmt, clippy `-D warnings`, tests against real engines.

## Rulings made in this plan (Rajiv to check)

1. **Money split:** delivery fee flat ₹30 (3 000 paise); platform commission 10 % of the item subtotal, rounded down; shop gets subtotal − commission. Rider earnings go to one **rider pool** account until Phase 3 assigns riders.
2. **TigerBeetle accounts:** `1` Razorpay clearing, `2` platform commission, `3` rider pool, shop payable = the shop's UUID as `u128`. Transfer ids are UUID v5 of the order id + leg name, so every retry is a no-op (`Exists`).
3. **Idempotency guard:** the conditional Postgres status update + deterministic transfer ids, instead of the spec's Redis key — a Redis key set before a crash would block the retry.
4. **Until riders exist (Phase 3), shop staff mark an order delivered.** Customers may cancel while `awaiting_payment` or `paid`; staff may cancel `paid` orders.
5. **Cancelling a paid order refunds it** through Razorpay (spec only says void; keeping the money would be wrong).
6. **One shop per cart/order.** Products with no stock row have stock 0.
7. **Sweeper runs inside the API** every 60 s (no new binary).
8. TigerBeetle host port **3001** (3000 is the usual dev-server port).

## Review Focus

1. A tampered or replayed callback/webhook → 400 `bad_signature` / processed once; balances don't double. (Task 6 tests.)
2. Payment that lands after the order was cancelled or expired → refunded, no pending transfers left. (Task 6 test.)
3. Two checkouts racing for the last unit → one 201, one 409 `out_of_stock`, stock never negative. (Task 3 test.)
4. A cart line carrying a `price_paise` → ignored; the order uses MongoDB's price. (Task 6 test.)
5. Customer B opening, cancelling or paying-callback for customer A's order → 404. (Task 6 test.)

---

### Task 1: `money` Compose profile, TigerBeetle, env

**Files:** Modify `deploy/compose.yaml`, `.env.example`, `.env`, README ports line.

- `tigerbeetle-format` (profile `money`): image above, `security_opt: [seccomp=unconfined]`, volume `tbdata:/data`, runs `format --cluster=0 --replica=0 --replica-count=1 --development /data/0_0.tigerbeetle` only when the file is missing (entrypoint `sh -c`; if the image has no shell, use the `restart: "no"` one-shot and ignore "file exists").
- `tigerbeetle`: depends on format completing, `start --addresses=0.0.0.0:3000 --development --cache-grid=256MiB /data/0_0.tigerbeetle`, port `3001:3000`, `mem_limit: 1g`.
- `.env`: `TB_ADDRESS=127.0.0.1:3001`, `RAZORPAY_API_BASE=https://api.razorpay.com`, `RAZORPAY_KEY_ID`, `RAZORPAY_KEY_SECRET`, `RAZORPAY_WEBHOOK_SECRET`, `PUBLIC_URL=http://127.0.0.1:8080`.

- [ ] `docker compose ... --profile core --profile money up -d --wait` twice → Expected: tigerbeetle running both times (second run does not re-format).

### Task 2: domain — orders and the money split

**Files:** Create `crates/domain/src/order.rs`; modify `lib.rs`, `error.rs`, `event.rs`.

**Produces:** `OrderId(pub Uuid)`; `OrderStatus { AwaitingPayment, Paid, Delivered, Cancelled, Expired }` with `as_str`/`parse`; `Quantity::new(u32)` 1..=99; `DELIVERY_FEE_PAISE = 3_000`; `split(subtotal: i64) -> Split { shop, commission, rider, total }`; event kinds `ORDER_PLACED`, `ORDER_PAID`, `ORDER_DELIVERED`, `ORDER_CANCELLED`, `ORDER_EXPIRED`; `OrderStatus::can_cancel(self, by_staff: bool) -> bool`.

- [ ] Tests first: `split(45_000)` → shop 40 500, commission 4 500, rider 3 000, total 48 000; `split(99)` → commission 9; `Quantity::new(0)`/`(100)` → `InvalidQuantity`; `can_cancel`: customer yes on AwaitingPayment/Paid, staff only Paid, nobody on Delivered/Cancelled/Expired. Watch fail, implement, pass.

### Task 3: Postgres — stock, orders, outbox

**Files:** Create `crates/adapters/migrations/0002_orders.sql`, `crates/adapters/src/pg/orders.rs`, `crates/adapters/tests/orders.rs`.

Tables: `inventory(product_id uuid pk, shop_id uuid fk, qty int check >= 0)`; `orders(id, shop_id, customer_id, status, subtotal_paise, delivery_paise, total_paise, payment_link_id text unique null, payment_id text unique null, created_at, updated_at)`; `order_lines(order_id, product_id, title, price_paise, qty, pk(order_id, product_id))`; `outbox(id uuid pk, subject text, payload jsonb, created_at, sent_at null)` + index on unsent.

**Produces (free functions on `&PgPool`, like `pg::shops`):** `set_stock`, `stock_for`(ids) → map; `place(NewOrder) -> Result<Order, RepoError::OutOfStock>` (one tx: conditional decrement per line, insert order + lines + outbox `order.placed`); `set_payment_link`; `get`; `list_for_customer`; `list_for_shop`; `transition(id, from: &[OrderStatus], to, payment_id: Option<&str>) -> Option<Order>` (conditional update + outbox event; restocks when `to` is Cancelled/Expired); `expire_older_than(minutes) -> Vec<Order>`; outbox: `unsent(limit)`, `mark_sent(ids)`.

- [ ] Tests first: place decrements stock and writes one outbox row; second order for the last unit → `OutOfStock`, qty stays 0; two concurrent `place` for qty 1 → exactly one Ok; transition from wrong status → None; cancel restocks; expire picks only old awaiting orders. Watch fail, implement, pass.

### Task 4: adapters — ledger, Razorpay, cart, raw publish

**Files:** Create `crates/adapters/src/{ledger.rs,razorpay.rs,cart.rs}` + tests; modify `bus.rs`.

- `Ledger::connect(addr)`, `ensure_accounts(shop)`, `hold(order, shop, Split)` (3 pending transfers, linked), `post(order)`, `void(order)`, `shop_balance(shop) -> Balance { pending, posted }`; `Exists`/`PendingTransferAlready*` count as success.
- `razorpay`: `callback_signature_ok(secret, link_id, ref_id, status, payment_id, sig)`, `webhook_signature_ok(secret, body, sig)` (HMAC-SHA256 hex, constant-time); `Razorpay::new(base, key_id, key_secret)`, `create_link(ref_id, amount, callback_url, expire_by) -> Link{id, short_url}`, `refund(payment_id, amount)`.
- `Cart::new(conn)`: `set(user, shop, product, qty)` (0 removes, TTL 24 h), `get(user, shop) -> BTreeMap<ProductId,u32>`, `clear`.
- `EventBus::publish_raw(subject_suffix, msg_id, bytes)`.

- [ ] Tests first: hold → shop pending 40 500; post → posted 40 500, pending 0; void → both 0; hold twice → same balances. Signatures: known vector computed in the test with `hmac` + a tampered one rejected. Razorpay client against a local axum fake asserting basic auth and body. Cart TTL set, qty 0 removes. Watch fail, implement, pass.

### Task 5: `relay` binary — outbox → NATS

**Files:** Create `apps/relay/{Cargo.toml,src/lib.rs,src/main.rs,tests/relay.rs}`; workspace member.

**Produces:** `relay::run_once(pool, bus, batch) -> usize` (publish unsent in `created_at, id` order, ack each, then `mark_sent`); `main` loops every 500 ms.

- [ ] Tests first: three outbox rows → three messages in order on `{prefix}.order.placed`; run twice → no duplicates (second run publishes 0); a row re-published with the same id is de-duplicated by JetStream. Watch fail, implement, pass.

### Task 6: API — cart, checkout, payment, deliver, cancel, ledger

**Files:** Create `apps/api/src/routes/{cart.rs,orders.rs,payments.rs}`, `apps/api/tests/orders.rs`; modify `state.rs` (`money: Option<Money { ledger, razorpay, key_secret, webhook_secret, public_url }>`), `config.rs`, `main.rs` (sweeper task), `lib.rs` (routes; `web_pages` skips `/payments/` and `/webhooks/`), `health.rs` (`tigerbeetle`), `error.rs`.

Routes: `PUT /shops/{id}/stock/{pid}` (ManageCatalog); `GET /shops/{id}/catalog` (public: title, price, image, stock); `GET|PUT /cart/{shop_id}` (PUT `{product_id, qty}`); `POST /cart/{shop_id}/checkout` → 201 `{order, payment_url}`; `GET /orders`, `GET /orders/{oid}`; `POST /orders/{oid}/cancel`; `GET /payments/razorpay/callback` → verify, confirm, 303 to `/orders/{oid}`; `POST /webhooks/razorpay` (`payment_link.paid`); `GET /shops/{id}/orders`, `POST /shops/{id}/orders/{oid}/deliver`, `POST /shops/{id}/orders/{oid}/cancel`; `GET /shops/{id}/ledger`.

`confirm(order, payment_id)`: if order is AwaitingPayment → `ledger.hold` then `transition(→Paid)`; if the transition loses (order Cancelled/Expired) → `ledger.void` + `razorpay.refund`; if already Paid with the same payment id → no-op.

- [ ] Tests first (Razorpay faked by a local axum server; real Postgres, Redis, NATS, Mongo, TigerBeetle): full flow checkout → callback → shop ledger pending 40 500 → deliver → posted; cancel paid → void + refund called + stock back; bad signature 400; callback replayed + webhook → one hold; payment after cancel → refund; cart line with price ignored; other customer 404 on get/cancel/callback; out of stock 409; empty cart 422 `cart_empty`; money off → 503. Watch fail, implement, pass.

### Task 7: web — shop storefront, cart, orders, ledger

**Files:** `apps/web/src/pages/{store.rs,cart.rs,orders.rs}`, `pages/shop.rs` (stock input, orders with Deliver/Cancel, ledger box), `pages/search.rs` (hit links to `/store/{shop}`), `api.rs`, `main.rs`, `style.css`.

- [ ] `trunk build --release`; browser at 360×800 with Razorpay test keys: sign up as owner, set stock, sign up as customer, add to cart, checkout → Razorpay test page → pay → back on order page "Paid"; owner sees ledger pending; Deliver → posted; second order cancelled → refunded. If test keys are absent, the order page shows the 503 message and the rest is verified by Task 6 tests.

### Task 8: CI, docs, end-to-end

- [ ] CI: add `--profile money`, run relay tests; README Phase 2 section; `docs/demo/phase-2.md`; full `fmt --check`, `clippy -D warnings`, `cargo test --workspace` → Expected: all pass.
