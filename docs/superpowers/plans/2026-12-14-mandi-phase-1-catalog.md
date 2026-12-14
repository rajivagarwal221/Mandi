# Mandi Phase 1 (Catalog) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Shop staff add products with photos; anyone searches the catalog (Hinglish synonyms, typos) from a Leptos web app that works at 360 px.

**Architecture:** MongoDB owns product content. Garage (S3) stores photos and the API serves them on the same origin. After each successful Mongo write the API publishes a full-document event to NATS JetStream (`mandi.product.upserted` / `mandi.product.deleted`); the `projector` binary's `search` consumer upserts into Meilisearch and acks only after the Meilisearch task succeeds. The Leptos CSR app is built with trunk and served by the API from `WEB_DIST`.

**Tech Stack:** mongodb 3.11, object_store 0.14 (`aws`), meilisearch-sdk 0.33, async-nats 0.53, chrono 0.4, axum `multipart`, leptos/leptos_router 0.8 (`csr`), gloo-net, trunk. Images: `mongo:8`, `getmeili/meilisearch:v1.60`, `dxflrs/garage:v2.6.0`.

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (sections 6, 7.1, 7.4, 8, 11, 12 row "1 Catalog").

## Global Constraints

- All application code is Rust; scripts/config may be YAML, TOML, shell.
- Free, self-hosted engines only; secrets in `.env`, referenced by variable name; `.env.example` gets placeholder values.
- Web: works at 360 px; every screen shows loading, empty and error states.
- Access control in the API: the user comes from the session, the role from Postgres for the shop in the URL; non-members get 404.
- "The customer never sends a price" applies to orders (Phase 2); in Phase 1 staff set the catalog price in MongoDB, stored as integer paise.
- One owner per fact: Mongo owns product content, Garage owns image bytes, Meilisearch is a projection rebuilt from NATS.
- Projectors are idempotent (upsert by product id) and ack only after the write succeeds; a rebuild test proves replay.
- Nothing needs every engine at once: the API still starts and serves Phase 0 routes when the `catalog` profile is off (catalog routes answer 503 `catalog_unavailable`).
- Every phase-0 rule still holds: fmt, clippy `-D warnings`, tests against real engines.

## Review Focus

1. Upload that is not an image (a PDF renamed `.jpg`, an empty file, >5 MiB) → 422 `invalid_image` / 413 `image_too_large`, nothing stored. (Task 5 tests.)
2. A product id from shop A used under shop B's URL by a member of B → 404, never edits A's product. (Task 5 test `product_in_other_shop_404`.)
3. NATS down when a product is saved → Mongo write kept, response 503 `event_publish_failed` telling the user to save again; saving again republishes. (Task 5 test with a bus pointed at a stream that is then deleted.)
4. `GET /images/...` with `..` or a key outside `products/` → 404, no arbitrary object read. (Task 5 test.)
5. Search with an empty or 200+ character query → 200 `[]` / 422 `query_too_long`, not a Meilisearch error. (Task 5 test.)

---

### Task 1: `catalog` Compose profile and Garage bootstrap

**Files:**
- Modify: `deploy/compose.yaml`, `.env.example`, `.env`
- Create: `deploy/garage/garage.toml`, `deploy/garage/setup.sh`

Services (profile `catalog`):
- `mongo`: `mongo:8`, `MONGO_INITDB_ROOT_USERNAME/PASSWORD` from `.env`, port 27017, `--wiredTigerCacheSizeGB 0.25`, healthcheck `mongosh --quiet --eval "db.adminCommand('ping').ok"`, 512m.
- `meilisearch`: `getmeili/meilisearch:v1.60`, `MEILI_MASTER_KEY`, `MEILI_ENV=development`, `MEILI_NO_ANALYTICS=true`, port 7700, healthcheck `curl -sf localhost:7700/health`, 512m.
- `garage`: `dxflrs/garage:v2.6.0`, config mounted at `/etc/garage.toml`, `GARAGE_RPC_SECRET` and `GARAGE_ADMIN_TOKEN` from env, S3 port 3900, admin 3903, healthcheck via `/garage status`, 128m. Volumes `garagemeta`, `garagedata`.

New `.env` keys: `MONGO_USER`, `MONGO_PASSWORD`, `MONGO_URL`, `MONGO_DB=mandi`, `MEILI_URL=http://localhost:7700`, `MEILI_MASTER_KEY`, `GARAGE_RPC_SECRET` (64 hex), `GARAGE_ADMIN_TOKEN`, `S3_ENDPOINT=http://localhost:3900`, `S3_REGION=garage`, `S3_BUCKET=mandi-images`, `S3_ACCESS_KEY_ID` (`GK` + 24 hex), `S3_SECRET_ACCESS_KEY` (64 hex), `WEB_DIST=apps/web/dist`.

`setup.sh` (idempotent, run after `up --wait`): assign the single node to zone `dc1` capacity `1G` and apply the layout if none is applied; `key import` the `.env` key pair (ignore "already exists"); `bucket create $S3_BUCKET` (ignore exists); `bucket allow --read --write --owner`.

- [ ] Step 1: `docker compose ... --profile core --profile catalog up -d --wait` → Expected: all six healthy.
- [ ] Step 2: `bash deploy/garage/setup.sh` twice → Expected: both exit 0; `/garage bucket info mandi-images` lists the key.

### Task 2: domain — product types, events, catalog permission

**Files:** Modify `crates/domain/src/{lib.rs,role.rs,error.rs}`; Create `crates/domain/src/{product.rs,event.rs}`.

**Interfaces — Produces:**
- `ProductId(pub Uuid)` (serde transparent, `new()` = v7).
- `Permission::ManageCatalog` — owner, manager **and** staff (spec §5: "shop staff manage the catalog").
- `ProductTitle::parse(&str)` trims, 1–120 chars; `Description::parse` ≤ 2000 chars (trimmed, may be empty); `PricePaise::new(i64)` 1..=10_000_000; `Attributes::parse(BTreeMap<String,String>)` ≤ 20 entries, key trimmed 1–40, value trimmed ≤ 200.
- `DomainError` gains `InvalidTitle, DescriptionTooLong, InvalidPrice, InvalidAttributes`.
- `Product { id, shop_id, title: String, description: String, price_paise: i64, attributes: BTreeMap<String,String>, images: Vec<String>, updated_at: DateTime<Utc> }` (serde).
- `Event<T> { id: Uuid, kind: String, version: u16, occurred_at: DateTime<Utc>, aggregate_id: Uuid, payload: T }` with `Event::new(kind, aggregate_id, payload)` (id v7, version 1, now).
- `ProductDeleted { id: ProductId, shop_id: ShopId }`; kinds `"product.upserted"`, `"product.deleted"`.

- [ ] Tests (RED first): `title_trims_and_limits` ("  Red roses " ok, "" and 121 chars err), `price_bounds` (0, -1, 10_000_001 err; 1 and 10_000_000 ok), `attributes_limits` (21 entries err, empty key err, 41-char key err), `staff_can_manage_catalog`, `event_roundtrips_json` (serialize then deserialize `Event<ProductDeleted>` equal).
- [ ] Run `cargo test -p domain` → Expected 12 passed.

### Task 3: adapters — Mongo products, Garage images, NATS bus, Meilisearch index

**Files:** Create `crates/adapters/src/{mongo.rs,images.rs,bus.rs,search.rs}`; tests `crates/adapters/tests/{mongo.rs,images.rs,bus.rs,search.rs}`.

**Interfaces — Produces:**
- `mongo::ProductRepo::new(db: mongodb::Database)`; `create(&Product)`, `get(ProductId) -> Option<Product>`, `list_for_shop(ShopId) -> Vec<Product>` (newest first), `update(&Product) -> Result<(), RepoError>` (NotFound when missing), `delete(ProductId) -> bool`, `push_image(ProductId, &str, max: usize) -> Result<Product, PushImageError>` (atomic `$push` guarded by `images.{max-1}` not existing; `PushImageError::{NotFound, Full, Db}`), `all() -> Vec<Product>`. `_id` stored as the UUID string.
- `images::ImageStore::from_env_parts(endpoint, region, bucket, key_id, secret, prefix: Option<&str>)`; `put(key, Bytes, content_type)`, `get(key) -> Option<(Bytes, String content_type)>`, `delete(key)`. Content type derived from extension.
- `images::sniff(&[u8]) -> Option<(&'static str ext, &'static str mime)>` for JPEG (`FF D8 FF`), PNG (`89 50 4E 47 0D 0A 1A 0A`), WebP (`RIFF....WEBP`).
- `bus::EventBus::connect(client: async_nats::Client, prefix: &str) -> Result<EventBus>`: ensures stream `prefix.to_uppercase()` with subjects `{prefix}.>`, file storage; `publish<T: Serialize>(&Event<T>)` to `{prefix}.{kind}` and awaits the JetStream ack; `prefix()`, `stream_name()`, `jetstream()`.
- `search::SearchIndex::new(url, key, index_uid)`; `configure()` (primary key `id`, searchable `title, description, attribute_values`, filterable `shop_id`, synonyms from `HINGLISH_SYNONYMS`, both directions); `upsert(&Product)`; `remove(ProductId)`; `clear()`; `search(q, limit) -> Vec<SearchHit>`; each write waits for its task and fails if the task failed. `SearchHit { id, shop_id, title, price_paise, image: Option<String> }`.
- `HINGLISH_SYNONYMS: &[(&str, &str)]`: gulab/rose, phool/flower, kela/banana, aloo/potato, pyaz/onion, tamatar/tomato, doodh/milk, chai/tea, mithai/sweets, sabzi/vegetables, roti/chapati, chawal/rice.

Test isolation: Mongo db `test_<uuid>` dropped at end; Garage prefix `test/<uuid>`; NATS prefix `t<uuid simple>` stream deleted at end; Meili index `products_<uuid simple>` deleted at end.

- [ ] Tests (RED first): mongo `create_get_update_delete`, `list_for_shop_newest_first_and_scoped`, `push_image_stops_at_max`; images `put_get_delete_roundtrip`, `sniff_detects_formats_and_rejects_pdf`; bus `publish_lands_in_stream`; search `gulab_finds_rose`, `typo_still_matches` ("rosse" → rose), `remove_drops_hit`.
- [ ] Run `cargo test -p adapters` (catalog profile up, setup done) → Expected 8 + 9 passed.

### Task 4: projector app — search consumer and rebuild

**Files:** Create `apps/projector/{Cargo.toml,src/lib.rs,src/main.rs}`, test `apps/projector/tests/search.rs`.

**Interfaces — Produces:**
- `projector::search::run(bus: &EventBus, index: &SearchIndex, durable: &str, shutdown: tokio::sync::watch::Receiver<bool>) -> anyhow::Result<()>` (returns when `shutdown` turns true): durable pull consumer on `{prefix}.product.>`, deliver all, explicit ack; `product.upserted` → `upsert`, `product.deleted` → `remove`; unknown kinds acked and logged; on write error no ack (redelivered).
- `projector::search::rebuild(bus, index, durable)`: delete the consumer, `clear()` the index, recreate the consumer from the stream start (run loop then replays).
- `main.rs`: `projector search` runs the loop; `projector rebuild search` rebuilds then runs. Config from env (`NATS_URL`, `MEILI_URL`, `MEILI_MASTER_KEY`); index `products`, prefix `mandi`.

- [ ] Tests (RED first): `upserted_event_becomes_searchable`, `deleted_event_removes_hit`, `rebuild_replays_into_empty_index` (index two products, `clear()`, rebuild, both found again), `replay_twice_is_idempotent` (same event published twice → one hit).
- [ ] Run `cargo test -p projector` → Expected 4 passed.

### Task 5: api — products, images, search

**Files:** Modify `apps/api/src/{lib.rs,state.rs,config.rs,main.rs,error.rs,routes/mod.rs,routes/health.rs}`; Create `apps/api/src/routes/{products.rs,images.rs,search.rs}`, `apps/api/tests/catalog.rs`; modify `apps/api/tests/http.rs` helper for the new `AppState` field.

**Interfaces:**
- `AppState` gains `catalog: Option<Catalog>`; `pub struct Catalog { products: ProductRepo, images: ImageStore, search: SearchIndex, bus: EventBus }`. `None` → every catalog route returns 503 `catalog_unavailable`.
- Config: catalog is on when `MONGO_URL` is set; then `MONGO_DB, MEILI_URL, MEILI_MASTER_KEY, S3_*` are required. Startup failure of any catalog engine logs a warning and leaves `catalog: None`.

Routes:
| Method & path | Auth | Result |
|---|---|---|
| `POST /shops/{id}/products` `{title, description?, price_paise, attributes?}` | ManageCatalog | 201 product |
| `GET /shops/{id}/products` | ViewShop | 200 list (`[]` when empty) |
| `PATCH /shops/{id}/products/{pid}` (any subset) | ManageCatalog | 200 product |
| `DELETE /shops/{id}/products/{pid}` | ManageCatalog | 204; image objects deleted best-effort |
| `POST /shops/{id}/products/{pid}/images` multipart field `file` | ManageCatalog | 201 product; 422 `invalid_image`, 413 `image_too_large` (> 5 MiB), 409 `too_many_images` (max 5) |
| `GET /images/products/{pid}/{file}` | public | bytes, `Content-Type`, `Cache-Control: public, max-age=31536000, immutable`; 404 otherwise |
| `GET /search?q=` | public | 200 hits (empty q → `[]`; > 200 chars → 422 `query_too_long`) |

Rules: a product whose `shop_id` differs from the URL shop → 404. Image key `products/{pid}/{uuid v7}.{ext}`; image URLs in responses are keys, the client prefixes `/images/`. Every successful write publishes the full product (or `ProductDeleted`); publish failure → 503 `event_publish_failed` ("Saved, but search may be out of date. Save again to retry."). Validation errors → 422 with codes `invalid_title`, `description_too_long`, `invalid_price`, `invalid_attributes`. `/health` adds `mongo`, `meilisearch`, `garage` ("ok"/"down", or "off" when catalog is `None`; "off" does not cause 503).

- [ ] Tests (RED first) in `tests/catalog.rs`: `staff_adds_product_and_lists_it`, `stranger_cannot_add_404`, `bad_price_422`, `product_in_other_shop_404`, `patch_updates_title`, `delete_then_list_empty`, `upload_png_then_fetch_image`, `upload_pdf_rejected_422`, `upload_over_5mib_413`, `sixth_image_409`, `image_path_traversal_404`, `search_finds_after_projector` (spawns the Task 4 loop in-process; searches "gulab" for a product titled "Red roses"), `search_empty_and_too_long`, `publish_failure_503_then_retry_ok`, `catalog_off_503`.
- [ ] Run `cargo test -p api` → Expected 19 + 15 passed.

### Task 6: web app (Leptos CSR) served by the API

**Files:** Create `apps/web/{Cargo.toml,index.html,style.css,src/main.rs,src/api.rs,src/pages/{search.rs,auth.rs,shops.rs,shop.rs}}`; modify `apps/api/src/lib.rs` (serve `WEB_DIST` with SPA fallback to `index.html` when the dir exists; API routes win).

Pages: `/` search (box, result cards with photo, title, ₹ price); `/login`, `/signup`; `/shops` (my shops, create shop); `/shops/:id` (products list, add-product form with ₹ price → paise, photo upload per product). Each data view renders loading, empty and error states; layout is a single column below 600 px; tap targets ≥ 44 px.

- [ ] Step: `trunk build --release` in `apps/web` → Expected: `dist/index.html` and a `.wasm`.
- [ ] Step: API test `serves_web_index_when_dist_present` (temp dir with `index.html`; `GET /shops/abc` with `Accept: text/html` → 200 html; `GET /me` still JSON 401).
- [ ] Step: browser check at 360×800: sign up, create shop, add "Red roses" ₹450 with a photo, search "gulab" → card shows photo and ₹450.

### Task 7: CI, docs, demo

**Files:** Modify `.github/workflows/ci.yml` (both profiles, run `setup.sh`, add wasm target + trunk build), `README.md`; Create `docs/demo/phase-1.md`.

- [ ] Run `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` → Expected all green (Phase 0 44 + Phase 1 new).
- [ ] Manual demo per `docs/demo/phase-1.md` at 360 px; `projector rebuild search` restores results after clearing the index.
