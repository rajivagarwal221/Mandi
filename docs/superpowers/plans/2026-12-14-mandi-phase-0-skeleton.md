# Mandi Phase 0 (Skeleton) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Rust workspace and a JSON API where a person can sign up, log in, create a shop, add staff with roles, and be refused anything their role doesn't allow, running against the `core` Docker profile (Postgres+PostGIS+pgvector, Redis, NATS).

**Architecture:** One axum binary (`apps/api`) built from three library crates: `domain` (pure types and rules, no I/O), `adapters` (Postgres access + migrations), `auth` (password hashing, Redis sessions, login rate limit). Every role check happens in the API on the server; the role comes from the database row for the session's user, never from the request.

**Tech Stack:** Rust stable (edition 2024), tokio, axum + axum-extra (cookies), sqlx (Postgres, runtime queries), redis, argon2, async-nats (health check only), Docker Compose.

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (sections 3, 8, 9, 11, 12 row "0 Skeleton")

## Global Constraints

- All application code is Rust. Other files are configuration or queries only: SQL, YAML, TOML, the Dockerfile, `.env`, Markdown.
- **Tests read `DATABASE_URL` and `REDIS_URL` from the environment.** Before `cargo test`, load `.env` into the shell. In Git Bash: `set -a; source .env; set +a`. In PowerShell: `Get-Content .env | ForEach-Object { if ($_ -match '^\s*([A-Z_]+)=(.*)$') { Set-Item "env:$($matches[1])" $matches[2] } }`. Keep the local password to letters and digits so it needs no escaping in the URL or the shell.
- Free and self-hosted only; every engine runs in Docker.
- Secrets live in `.env` (git-ignored) and are referenced by variable name; `.env.example` is committed with placeholder values.
- Access control is enforced in the API on the server; the role and user always come from the session plus the database, never from the request body.
- Phase 0 has no web UI. The Leptos front end starts in Phase 1, where the 360 px rule applies. (My call: putting Leptos in Phase 0 would double the scope before any data exists to show.)
- Dependencies are added with `cargo add` (latest stable at the time); do not hand-write version numbers.
- sqlx is used with runtime-checked queries (`sqlx::query_as` + `FromRow`), not the `query!` macros, so builds never need a live database or offline query data.
- Commits: confirm with Rajiv once at the start of execution that per-task commits are OK. Until then, skip the commit steps.
- Windows + Git Bash/PowerShell; paths in commands are relative to `C:\Users\araji\AI\Database`.

## Review Focus

1. **Email in a different case or with spaces** ("Priya@X.com " at signup, "priya@x.com" at login) must be one account. A second signup that differs only in case must get 409, including when two arrive at the same moment (the database unique index decides, not a pre-check). Tests: Task 2 `email_is_normalised`, Task 3 `duplicate_email_any_case_is_rejected`, Task 5 `signup_twice_different_case_409`.
2. **Someone probing shops they don't belong to** must get 404, the same as for a shop that doesn't exist, so shop IDs leak nothing. A malformed ID in the path must get 400, not 500. Tests: Task 5 `non_member_gets_404`, `bad_uuid_gets_400`.
3. **Role escalation:** a manager adding staff, anyone adding a second owner, or the owner adding themselves again must all be refused. Tests: Task 2 `permission_matrix`, Task 5 `manager_can_rename_but_cannot_add_members_403`, `cannot_add_owner_role_422`, `adding_existing_member_409`.
4. **Old, forged or logged-out session cookies** must get 401, never 500, and a cookie stops working the moment its user logs out. Tests: Task 4 `revoked_token_is_gone`, Task 5 `logout_then_reuse_cookie_401`, `garbage_cookie_401`.
5. **Password guessing:** the 6th wrong password for one email within 15 minutes gets 429. An unknown email takes as long as a wrong password (a dummy hash is checked), so nobody can find out which emails exist. Tests: Task 4 `limiter_blocks_after_five`, Task 5 `sixth_bad_login_429`, `unknown_email_and_wrong_password_same_response`.

---

### Task 0 (Rajiv, by hand): Install the Rust toolchain

Rust isn't installed on this laptop (`cargo` was not found on 2026-12-14). Docker 29.9 and Compose v5.6 are already installed.

- [ ] **Step 1:** Install Rust from https://rustup.rs. When `rustup-init` asks about Visual Studio prerequisites, choose option 1 (quick install of the C++ build tools), then accept the default toolchain.
- [ ] **Step 2:** Open a new terminal and run `cargo --version` and `rustc --version`. Expected: both print a version and `rustc` is 1.85 or newer (edition 2024 needs 1.85).
- [ ] **Step 3:** Run `rustup component add clippy rustfmt`. Expected: "is up to date" or "installed".

---

### Task 1: Workspace, Compose core profile, environment

**Files:**
- Create: `Cargo.toml` first (workspace: members `crates/domain`, `crates/adapters`, `crates/auth`, `apps/api`; `resolver = "3"`; shared `[workspace.package] edition = "2024"`)
- Create: `crates/domain/`, `crates/adapters/`, `crates/auth/` (via `cargo new --lib`), `apps/api/` (via `cargo new`). In each member's `Cargo.toml`, replace `edition = "2024"` with `edition.workspace = true`. `cargo new` sees the existing git repo and doesn't create nested ones.
- Create: `.gitignore` (`/target`, `.env`)
- Create: `.env.example`
- Create: `deploy/compose.yaml`
- Create: `deploy/postgres/Dockerfile`
- Create: `rust-toolchain.toml` (`channel = "stable"`, components `clippy`, `rustfmt`)

**Interfaces:**
- Produces: env vars used by every later task: `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DB`, `DATABASE_URL`, `REDIS_URL`, `NATS_URL`, `BIND_ADDR`, `COOKIE_SECURE`.

- [ ] **Step 1: Write `.env.example`** with exactly these keys:

```
POSTGRES_USER=mandi
POSTGRES_PASSWORD=change-me
POSTGRES_DB=mandi
DATABASE_URL=postgres://mandi:change-me@localhost:5432/mandi
REDIS_URL=redis://localhost:6379
NATS_URL=nats://localhost:4222
BIND_ADDR=127.0.0.1:8080
COOKIE_SECURE=false
```

Then copy it to `.env` and set a real local password in both `POSTGRES_PASSWORD` and `DATABASE_URL`.

- [ ] **Step 2: Write `deploy/postgres/Dockerfile`:** `FROM postgis/postgis:17-3.5`, then `apt-get update && apt-get install -y --no-install-recommends postgresql-17-pgvector && rm -rf /var/lib/apt/lists/*`.

- [ ] **Step 3: Write `deploy/compose.yaml`.** Use project name `mandi`; every service gets `profiles: ["core"]`, a healthcheck and a named volume:
  - `postgres`: build `./postgres`, `environment:` `POSTGRES_USER: ${POSTGRES_USER}`, `POSTGRES_PASSWORD: ${POSTGRES_PASSWORD}`, `POSTGRES_DB: ${POSTGRES_DB}` (filled from `--env-file .env`), port `5432:5432`, healthcheck `pg_isready -U $${POSTGRES_USER}`, `mem_limit: 512m`
  - `redis`: `redis:8`, port `6379:6379`, healthcheck `redis-cli ping`, `mem_limit: 128m`
  - `nats`: `nats:2-alpine` (the plain `nats:2` image has no shell, so it can't run a healthcheck), command `-js -sd /data -m 8222`, volume at `/data`, ports `4222:4222` and `8222:8222`, healthcheck `wget -qO- http://localhost:8222/healthz`, `mem_limit: 128m`

- [ ] **Step 4: Start it and check health.**
Run: `docker compose -f deploy/compose.yaml --env-file .env --profile core up -d --wait`
Expected: all three services report `Healthy`.

- [ ] **Step 5: Check the extensions exist.**
Run: `docker compose -f deploy/compose.yaml exec postgres psql -U mandi -d mandi -c "select name from pg_available_extensions where name in ('postgis','vector') order by name"`
Expected: two rows, `postgis` and `vector`.

- [ ] **Step 6: Check the workspace builds.** Run `cargo build`. Expected: finishes with no errors.

- [ ] **Step 7: Commit** `Cargo.toml rust-toolchain.toml .gitignore .env.example deploy crates apps` with message `chore: workspace and core compose profile`.

---

### Task 2: `domain` crate: validated types and the role matrix

**Files:**
- Create: `crates/domain/src/lib.rs` (re-exports), `crates/domain/src/ids.rs`, `crates/domain/src/user.rs`, `crates/domain/src/shop.rs`, `crates/domain/src/role.rs`
- Tests: unit tests in each file (`#[cfg(test)] mod tests`)
- Dependencies: `uuid` (features `v7`, `serde`), `serde` (`derive`), `thiserror`

**Interfaces:**
- Produces:
  - `pub struct UserId(pub Uuid)`, `pub struct ShopId(pub Uuid)`: both `Copy, Eq, Hash, Debug, Serialize, Deserialize`, with `::new()` that returns a UUID v7
  - `pub struct Email(String)` with `Email::parse(&str) -> Result<Email, DomainError>` and `as_str(&self) -> &str`
  - `pub struct Password(String)` with `Password::parse(&str) -> Result<Password, DomainError>` and `expose(&self) -> &str`; its `Debug` prints `Password(***)`
  - `pub struct ShopName(String)` with `ShopName::parse(&str) -> Result<ShopName, DomainError>` and `as_str`
  - `pub enum Role { Owner, Manager, Staff }`, serde `rename_all = "lowercase"`, with `as_str(&self) -> &'static str` and `Role::from_db(&str) -> Option<Role>`
  - `pub enum Permission { ViewShop, EditShop, ManageMembers }`
  - `impl Role { pub fn can(self, p: Permission) -> bool }`
  - `pub enum DomainError { InvalidEmail, PasswordTooShort, PasswordTooLong, InvalidShopName }` (`thiserror`)
  - Derives the tests rely on: `Email` and `ShopName` are `Debug, Clone, PartialEq, Eq`; `DomainError` is `Debug, Clone, Copy, PartialEq, Eq`; `Role` and `Permission` are `Debug, Clone, Copy, PartialEq, Eq`. `Password` is `Clone` with the hand-written `Debug` only.

Rules (my calls): an email is trimmed and lowercased, and must contain exactly one `@` with a non-empty part before it and a `.` somewhere in the part after it, with at most 254 characters. A password must be 10 to 128 characters, counted as `chars()`, and is not trimmed. A shop name is trimmed and must be 1 to 80 characters.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn email_is_normalised() {
    assert_eq!(Email::parse("  Priya@X.com ").unwrap().as_str(), "priya@x.com");
}
#[test] fn email_rejects_garbage() {
    for bad in ["", "priya", "@x.com", "priya@", "priya@x", "a@b@c.com"] {
        assert_eq!(Email::parse(bad), Err(DomainError::InvalidEmail), "{bad}");
    }
}
#[test] fn password_bounds() {
    assert_eq!(Password::parse("short").unwrap_err(), DomainError::PasswordTooShort);
    assert!(Password::parse("tenchars!!").is_ok());
    assert_eq!(Password::parse(&"x".repeat(129)).unwrap_err(), DomainError::PasswordTooLong);
}
#[test] fn password_debug_hides_value() {
    assert_eq!(format!("{:?}", Password::parse("supersecret1").unwrap()), "Password(***)");
}
#[test] fn shop_name_bounds() {
    assert_eq!(ShopName::parse("  Sidhi Florals ").unwrap().as_str(), "Sidhi Florals");
    assert_eq!(ShopName::parse("   ").unwrap_err(), DomainError::InvalidShopName);
    assert_eq!(ShopName::parse(&"a".repeat(81)).unwrap_err(), DomainError::InvalidShopName);
}
#[test] fn permission_matrix() {
    use Permission::*; use Role::*;
    assert!(Owner.can(ViewShop) && Owner.can(EditShop) && Owner.can(ManageMembers));
    assert!(Manager.can(ViewShop) && Manager.can(EditShop) && !Manager.can(ManageMembers));
    assert!(Staff.can(ViewShop) && !Staff.can(EditShop) && !Staff.can(ManageMembers));
}
#[test] fn role_db_round_trip() {
    for r in [Role::Owner, Role::Manager, Role::Staff] { assert_eq!(Role::from_db(r.as_str()), Some(r)); }
    assert_eq!(Role::from_db("admin"), None);
}
```

- [ ] **Step 2: Run them and see them fail.** Run `cargo test -p domain`. Expected: compile errors for the missing types.
- [ ] **Step 3: Implement the interfaces above.** `Role::can` is a `match` on `(self, p)`.
- [ ] **Step 4: Run them and see them pass.** Run `cargo test -p domain`. Expected: 7 passed.
- [ ] **Step 5: Commit** `crates/domain` with message `feat(domain): validated user/shop types and role matrix`.

---

### Task 3: `adapters` crate: schema and Postgres repositories

**Files:**
- Create: `crates/adapters/migrations/0001_core.sql`
- Create: `crates/adapters/src/lib.rs` (`pub mod pg;`), `crates/adapters/src/pg/mod.rs`, `crates/adapters/src/pg/users.rs`, `crates/adapters/src/pg/shops.rs`
- Test: `crates/adapters/tests/pg.rs`
- Dependencies: `sqlx` (features `runtime-tokio`, `tls-rustls`, `postgres`, `uuid`, `chrono`, `migrate`, `macros`), `chrono` (`serde`), `uuid`, `thiserror`, `domain` (path), dev: `tokio` (`macros`, `rt-multi-thread`)

**Interfaces:**
- Consumes: `UserId, ShopId, Email, ShopName, Role` from Task 2.
- Produces (all `async`, all take `&PgPool` first):
  - `pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");`
  - `pub enum RepoError { EmailTaken, AlreadyMember, NotFound, Db(sqlx::Error) }`; `From<sqlx::Error>` maps unique-violation code `23505` on `users_email_key` to `EmailTaken`, and on `shop_members_pkey` to `AlreadyMember`
  - `pub struct UserRecord { pub id: UserId, pub email: String, pub password_hash: String }`
  - `users::create(pool, email: &Email, password_hash: &str) -> Result<UserId, RepoError>`
  - `users::find_by_email(pool, email: &Email) -> Result<Option<UserRecord>, RepoError>`
  - `users::find_by_id(pool, id: UserId) -> Result<Option<UserRecord>, RepoError>`
  - `shops::create_with_owner(pool, owner: UserId, name: &ShopName) -> Result<ShopId, RepoError>` (inserts the shop and the owner membership in one transaction)
  - `pub struct ShopSummary { pub id: ShopId, pub name: String, pub role: Role }`
  - `shops::list_for_user(pool, user: UserId) -> Result<Vec<ShopSummary>, RepoError>`, ordered by `shops.created_at`
  - `shops::role_of(pool, shop: ShopId, user: UserId) -> Result<Option<Role>, RepoError>`
  - `shops::get(pool, shop: ShopId) -> Result<Option<(ShopId, String)>, RepoError>`
  - `shops::rename(pool, shop: ShopId, name: &ShopName) -> Result<(), RepoError>` (`NotFound` if 0 rows)
  - `shops::add_member(pool, shop: ShopId, user: UserId, role: Role) -> Result<(), RepoError>`
  - `pub struct MemberSummary { pub user_id: UserId, pub email: String, pub role: Role }`
  - `shops::list_members(pool, shop: ShopId) -> Result<Vec<MemberSummary>, RepoError>`, owner first, then by email

- [ ] **Step 1: Write `0001_core.sql`:**

```sql
create extension if not exists postgis;
create extension if not exists vector;

create table users (
  id uuid primary key,
  email text not null,
  password_hash text not null,
  created_at timestamptz not null default now(),
  constraint users_email_key unique (email),
  constraint users_email_lower check (email = lower(email))
);

create table shops (
  id uuid primary key,
  name text not null check (char_length(name) between 1 and 80),
  created_by uuid not null references users(id),
  created_at timestamptz not null default now()
);

create table shop_members (
  shop_id uuid not null references shops(id) on delete cascade,
  user_id uuid not null references users(id) on delete cascade,
  role text not null check (role in ('owner','manager','staff')),
  added_at timestamptz not null default now(),
  constraint shop_members_pkey primary key (shop_id, user_id)
);

-- at most one owner per shop
create unique index shop_members_one_owner on shop_members (shop_id) where role = 'owner';
```

- [ ] **Step 2: Write the failing tests** in `crates/adapters/tests/pg.rs`. Each test is `#[sqlx::test(migrator = "adapters::pg::MIGRATOR")] async fn name(pool: PgPool)` and reads `DATABASE_URL` from the environment (see Global Constraints). `RepoError` holds a `sqlx::Error`, which can't be compared with `==`, so assert error cases with `assert!(matches!(result, Err(RepoError::EmailTaken)))`. Tests:
  - `create_and_find_user`: create `priya@x.com`; `find_by_email` returns the same id and hash; `find_by_id` agrees.
  - `duplicate_email_any_case_is_rejected`: create `Email::parse("Priya@X.com")`, then `Email::parse("priya@x.com")` → `Err(RepoError::EmailTaken)`.
  - `shop_creation_makes_owner`: `create_with_owner` → `role_of` = `Some(Role::Owner)`; `list_for_user` has one item with `role == Role::Owner`.
  - `non_member_has_no_role`: a second user → `role_of` = `None`.
  - `add_member_twice_is_rejected`: add staff → OK; add again as manager → `Err(RepoError::AlreadyMember)`.
  - `second_owner_is_rejected_by_db`: `add_member(.., Role::Owner)` on a shop that already has an owner → `Err(RepoError::Db(_))` (the partial unique index; the API stops this earlier, and this test proves the database is the backstop).
  - `rename_missing_shop_is_not_found`: `rename(ShopId::new(), ..)` → `Err(RepoError::NotFound)`.
  - `members_listed_owner_first`: an owner `zed@x.com` and staff `amy@x.com` → the first item is the owner.

- [ ] **Step 3: Run them and see them fail.** Run `cargo test -p adapters`. Expected: compile errors for the missing module or functions.
- [ ] **Step 4: Implement the interfaces above** using `sqlx::query_as` with `#[derive(sqlx::FromRow)]` row structs inside the module, converting to the public types. Read the `RepoError` constraint name from `sqlx::Error::Database(e).constraint()`.
- [ ] **Step 5: Run them and see them pass.** Run `cargo test -p adapters`. Expected: 8 passed.
- [ ] **Step 6: Commit** `crates/adapters` with message `feat(adapters): core schema and user/shop repositories`.

---

### Task 4: `auth` crate: password hashing, Redis sessions, login limiter

**Files:**
- Create: `crates/auth/src/lib.rs`, `crates/auth/src/password.rs`, `crates/auth/src/session.rs`, `crates/auth/src/limiter.rs`
- Test: `crates/auth/tests/redis.rs` (sessions and limiter, against the core Redis); unit tests in `password.rs`
- Dependencies: `argon2`, `rand`, `base64`, `sha2`, `redis` (features `tokio-comp`, `connection-manager`), `thiserror`, `domain` (path), `uuid`, dev: `tokio`

**Interfaces:**
- Consumes: `Password`, `UserId` from Task 2.
- Produces:
  - `password::hash(p: &Password) -> Result<String, AuthError>` (Argon2id, the crate's default parameters, PHC string)
  - `password::verify(p: &Password, phc: &str) -> bool` (`false` on a malformed hash, never panics)
  - `password::verify_dummy(p: &Password)`: runs one verify against a fixed hash built once (`std::sync::LazyLock`) so an unknown email costs the same time as a wrong password
  - `pub struct SessionToken(String)` with `as_str`, from 32 random bytes in URL-safe base64 with no padding
  - `pub struct SessionStore { conn: redis::aio::ConnectionManager, ttl_secs: u64 }`, `Clone`
  - `SessionStore::new(conn, ttl_secs: u64) -> Self`; the API uses `604_800` (7 days)
  - `SessionStore::create(&self, user: UserId) -> Result<SessionToken, AuthError>`: stores key `session:{hex(sha256(token))}` → the user UUID string, with `EX ttl`
  - `SessionStore::get(&self, token: &str) -> Result<Option<UserId>, AuthError>`
  - `SessionStore::revoke(&self, token: &str) -> Result<(), AuthError>`
  - `pub struct LoginLimiter { conn, max_failures: u32, window_secs: u64 }`, `Clone`, built with `LoginLimiter::new(conn: ConnectionManager, max_failures: u32, window_secs: u64) -> Self`; the API uses `5` and `900`
  - Both stores are built from one `redis::Client::open(url)?.get_connection_manager().await?`; `ConnectionManager` is cheap to clone.
  - `LoginLimiter::is_blocked(&self, email: &str) -> Result<bool, AuthError>`: true when failures ≥ `max_failures`
  - `LoginLimiter::record_failure(&self, email: &str) -> Result<(), AuthError>`: `INCR login_fail:{email}`, set `EXPIRE window` only when the count becomes 1
  - `LoginLimiter::clear(&self, email: &str) -> Result<(), AuthError>`: called after a successful login
  - `pub enum AuthError { Hash, Redis(redis::RedisError) }`

- [ ] **Step 1: Write the failing tests.**
  - Unit: `hash_then_verify` (right password → true, wrong → false), `verify_bad_hash_is_false` (`verify(p, "not-a-hash") == false`), `hashes_are_salted` (two hashes of the same password differ).
  - Redis (each test uses a unique email or token, and `REDIS_URL` from the environment): `session_round_trip` (create → get = Some(user)), `revoked_token_is_gone` (create → revoke → get = None), `unknown_token_is_none`, `token_is_not_stored_raw` (Redis `EXISTS session:{token}` = 0), `limiter_blocks_after_five` (5× `record_failure` → `is_blocked` true; after `clear` → false), `limiter_window_is_set` (after one failure, `TTL login_fail:{email}` is in `1..=900`).
- [ ] **Step 2: Run them and see them fail.** Run `cargo test -p auth`. Expected: compile errors.
- [ ] **Step 3: Implement the interfaces above.**
- [ ] **Step 4: Run them and see them pass.** Run `cargo test -p auth`. Expected: 9 passed.
- [ ] **Step 5: Commit** `crates/auth` with message `feat(auth): argon2 passwords, redis sessions, login limiter`.

---

### Task 5: `api` app: routes, the session extractor, role enforcement

**Files:**
- Create: `apps/api/src/lib.rs` (`pub fn router(state: AppState) -> Router`), `apps/api/src/main.rs`, `apps/api/src/config.rs`, `apps/api/src/state.rs`, `apps/api/src/error.rs`, `apps/api/src/extract.rs`, `apps/api/src/routes/{mod.rs,auth.rs,shops.rs,health.rs}`
- Test: `apps/api/tests/http.rs`
- Dependencies: `axum`, `axum-extra` (feature `cookie`), `tokio` (`full`), `serde`, `serde_json`, `tracing`, `tracing-subscriber` (`env-filter`), `dotenvy`, `async-nats`, `uuid`, `domain`, `adapters`, `auth` (paths); dev: `tower` (`util`), `http-body-util`

**Interfaces:**
- Consumes: everything in Tasks 2–4.
- Produces:
  - `pub struct AppState { pub pool: PgPool, pub sessions: SessionStore, pub limiter: LoginLimiter, pub nats: Option<async_nats::Client>, pub cookie_secure: bool }`, `Clone`
  - `pub fn router(state: AppState) -> Router`
  - `pub struct CurrentUser { pub id: UserId, pub email: String, pub token: String }`: an axum extractor that takes the token from the `mandi_session` cookie, or else from an `Authorization: Bearer <token>` header (the spec's Tauri apps use the header), calls `SessionStore::get`, then `users::find_by_id`; any miss → `ApiError::Unauthorized`
  - `pub struct ApiJson<T>(pub T)`: a JSON body extractor whose rejection becomes `ApiError` (`422 invalid_body` for missing or wrong fields, `415 unsupported_media_type` for a non-JSON content type), so **every** error the API returns has the same JSON shape. Use it instead of axum's `Json` for request bodies.
  - `async fn require(state: &AppState, shop: ShopId, user: UserId, p: Permission) -> Result<Role, ApiError>`: no membership → `NotFound`; membership without the permission → `Forbidden`
  - `pub enum ApiError { BadRequest(&'static str), Unauthorized, Forbidden, NotFound, Conflict(&'static str), Unprocessable(&'static str), UnsupportedMediaType, TooManyRequests, Internal }` implementing `IntoResponse` as JSON `{"error": "<code>", "message": "<text>"}`. `Internal` logs the cause with `tracing::error!` and never sends it to the client.

**Routes (exact behaviour):**

| Method & path | Body | Success | Failures |
|---|---|---|---|
| `POST /auth/signup` | `{"email","password"}` | 201 `{"id","email"}` + `Set-Cookie` | 422 `invalid_email` / `password_too_short` / `password_too_long`; 409 `email_taken` |
| `POST /auth/login` | `{"email","password"}` | 200 `{"id","email"}` + `Set-Cookie` | 401 `invalid_credentials` (same body for unknown email and wrong password); 429 `too_many_attempts` |
| `POST /auth/logout` | none | 204, session revoked, cookie cleared | 401 |
| `GET /me` | none | 200 `{"id","email"}` | 401 |
| `POST /shops` | `{"name"}` | 201 `{"id","name","role":"owner"}` | 401; 422 `invalid_shop_name` |
| `GET /shops` | none | 200 `[{"id","name","role"}]` (`[]` when none) | 401 |
| `GET /shops/{id}` | none | 200 `{"id","name","role"}` | 400 `bad_id`; 401; 404 |
| `PATCH /shops/{id}` | `{"name"}` | 200 `{"id","name","role"}` | 400; 401; 403; 404; 422 |
| `GET /shops/{id}/members` | none | 200 `[{"user_id","email","role"}]` | 400; 401; 404 |
| `POST /shops/{id}/members` | `{"email","role"}` | 201 `{"user_id","email","role"}` | 400; 401; 403 (not owner); 404; 422 `cannot_add_owner` (role `owner`) or `no_such_user`; 409 `already_member` |
| `GET /health` | none | 200 `{"postgres":"ok","redis":"ok","nats":"ok"}` | 503 with the failing part set to `"down"` |

Cookie: `mandi_session=<token>; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800`, plus `Secure` when `COOKIE_SECURE=true`. Logout clears it with the same attributes and `Max-Age=0`.

Login order:
1. If the email doesn't parse, return 401 `invalid_credentials` (not 422), the same as any other failed login.
2. If `is_blocked` → 429, before any hashing.
3. Look up the user. If unknown → `verify_dummy`, `record_failure`, 401.
4. If the password is wrong → `record_failure`, 401.
5. If it is right → `clear`, then create the session.

Request bodies use `ApiJson` (above). Requiring a JSON content type also blocks cross-site form posts. Malformed path UUIDs are mapped to 400 `bad_id` with a custom `Path` rejection.

Known trade-offs (accepted for Phase 0, written down so they aren't mistaken for bugs):
- Signup's 409 `email_taken` reveals that an email is registered. Hiding that needs email verification, which needs a mail sender, and that is out of scope.
- The per-email limiter means someone can lock a real user out for 15 minutes by guessing wrong 5 times.

`/health` checks Postgres (`select 1`), Redis (`PING`) and NATS (connection state), each wrapped in a **2-second `tokio::time::timeout`**, so a stopped engine shows `"down"` instead of hanging the request.

`main.rs`: load `.env` with `dotenvy`, read the config (missing variable → exit with a message naming it), connect Postgres, run `adapters::pg::MIGRATOR.run(&pool)`, connect Redis (`ConnectionManager`) and NATS (failure → log a warning, `nats: None`), bind `BIND_ADDR`, and serve with `tracing` request logs.

- [ ] **Step 1: Write the failing tests** in `apps/api/tests/http.rs`. Each test is `#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]`. It builds `AppState` from the test pool plus Redis from `REDIS_URL` (with `nats: None`, so `/health` is not tested here; it is checked by hand in Task 6), calls `router(state)` with `tower::ServiceExt::oneshot`, and carries the cookie between requests by hand. Use one helper, `async fn call(app: &Router, method, path, cookie: Option<&str>, body: Option<Value>) -> (StatusCode, Option<String> /*set-cookie*/, Value)`, and a unique email per test (UUID prefix) so the Redis limiter keys never collide.
  - `signup_sets_cookie_and_me_works`: 201; the cookie contains `HttpOnly` and `SameSite=Lax`; `GET /me` with it → 200 and the same email.
  - `signup_twice_different_case_409`: `A@x.com` then `a@x.com` → 409 `email_taken`.
  - `login_wrong_password_401` and `unknown_email_and_wrong_password_same_response`: both return 401 with an identical JSON body.
  - `sixth_bad_login_429`: 5 wrong → 401 each; the 6th, even with the *right* password → 429.
  - `logout_then_reuse_cookie_401`: logout → 204; `GET /me` with the old cookie → 401.
  - `garbage_cookie_401`: `mandi_session=zzz` → 401 (not 500).
  - `bearer_token_works`: take the token from signup's cookie and send it as `Authorization: Bearer <token>` with no cookie → `GET /me` 200; `Authorization: Bearer zzz` → 401.
  - `bad_json_body_is_json_error`: `POST /shops` with body `{"nam":"x"}` → 422 with JSON `"error":"invalid_body"`; with content type `text/plain` → 415 with JSON `"error":"unsupported_media_type"`.
  - `create_and_list_shop`: `POST /shops {"name":"  Sidhi Florals "}` → 201, name `Sidhi Florals`, role `owner`; `GET /shops` → length 1.
  - `empty_shop_list_is_empty_array`: a new user → `GET /shops` → 200 `[]`.
  - `non_member_gets_404`: user B → `GET /shops/{A's shop}` → 404; `GET /shops/{random uuid}` → 404 with an identical body.
  - `bad_uuid_gets_400`: `GET /shops/not-a-uuid` → 400 `bad_id`.
  - `owner_adds_staff_and_staff_can_view_not_edit`: the owner adds B as `staff` → 201; B `GET` → 200 role `staff`; B `PATCH` → 403.
  - `manager_can_rename_but_cannot_add_members_403`: the owner adds B as `manager`; B `PATCH` → 200; B `POST /members` → 403.
  - `cannot_add_owner_role_422`: the owner posts role `owner` → 422 `cannot_add_owner`.
  - `adding_existing_member_409`: add B twice → 409; the owner adds their own email → 409.
  - `add_unknown_email_422`: → 422 `no_such_user`.
  - `members_list_owner_first`: → the first item's role is `owner`.
- [ ] **Step 2: Run them and see them fail.** Run `cargo test -p api`. Expected: compile errors for `router` and `AppState`.
- [ ] **Step 3: Implement the interfaces and the route table above.**
- [ ] **Step 4: Run them and see them pass.** Run `cargo test -p api`. Expected: 19 passed.
- [ ] **Step 5: Commit** `apps/api` with message `feat(api): auth, shops and members with server-side role checks`.

---

### Task 6: CI, README, Phase 0 demo

**Files:**
- Create: `.github/workflows/ci.yml`
- Create: `README.md` (what Mandi is, one paragraph; prerequisites; the run commands below; link to the spec)
- Create: `docs/demo/phase-0.md`

**Interfaces:**
- Consumes: the Compose file (Task 1) and the API (Task 5).

- [ ] **Step 1: Write `ci.yml`:** run on `push` and `pull_request` on `ubuntu-latest`. Steps: checkout; `dtolnay/rust-toolchain@stable` with `clippy, rustfmt`; `Swatinem/rust-cache@v2`; `cp .env.example .env`; `docker compose -f deploy/compose.yaml --env-file .env --profile core up -d --wait`; `cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace` with `DATABASE_URL` and `REDIS_URL` exported from `.env`.
- [ ] **Step 2: Run the same checks locally.**
Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: no formatting diff, no clippy warnings, every test passes (7 + 8 + 9 + 19 = 43).
- [ ] **Step 3: Write `docs/demo/phase-0.md`:** a PowerShell walkthrough using `Invoke-RestMethod -WebSession` for two people (an owner and a staff member). It covers sign up, create a shop, add staff, the staff member reads the shop (200) and tries to rename it (403), a stranger is refused (404), logout, and the old session is refused (401).
- [ ] **Step 4: Run the demo by hand.** Start the API with `cargo run -p api`, then run the walkthrough. Expected: every status code matches the document. `GET http://127.0.0.1:8080/health` → `{"postgres":"ok","redis":"ok","nats":"ok"}`. Then run `docker compose -f deploy/compose.yaml stop redis` and check that `/health` returns 503 with `"redis":"down"`. Restart Redis afterwards.
- [ ] **Step 5: Commit** `.github README.md docs/demo` with message `chore: ci checks, readme and phase 0 demo`.

---

## Spec coverage

| Spec item (Phase 0) | Task |
|---|---|
| Cargo workspace layout (§8) | 1 (apps not needed yet are added in their own phase) |
| Compose `core` profile: Postgres+PostGIS+pgvector, Redis, NATS (§11) | 1 |
| argon2 passwords, HttpOnly cookie or Bearer token, Redis sessions, user from the session and role from Postgres for the shop in the URL (§8 Auth) | 2, 4, 5 |
| Staff roles enforced (§12 Phase 0 demo) | 2, 3, 5 |
| `cargo fmt --check`, `clippy -D warnings`, `cargo test` (§9) | 6 |
| Integration tests against real engines (§9) | 3, 4, 5. **My call:** use the Compose engines through `#[sqlx::test]` instead of `testcontainers`; it is the same real engine, simpler on Windows, and each test still gets a fresh database |
| Secrets in `.env` (§3) | 1 |
