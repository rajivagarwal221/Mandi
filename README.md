# Mandi

A commerce and delivery platform for Mumbai's neighbourhood shops, written in Rust, built to show when each of 14 database types is the right tool and to measure each against plain PostgreSQL. Design: [docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md](docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md).

**Status: Phase 0 (skeleton).** A JSON API with sign-up and login, shops, and staff roles enforced on the server, running on PostgreSQL (with PostGIS and pgvector), Redis and NATS.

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

Ports used: Postgres `5433` and Redis `6380` (not 5432 and 6379, to avoid clashing with other local containers), NATS `4222` and `8222`.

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
| `apps/api` | The axum HTTP API. |
| `deploy/` | Docker Compose profiles and the Postgres image. |

## Phase 1: catalog

Products live in MongoDB, photos in Garage, and search in Meilisearch, kept in step by the `projector` over NATS. Start with both compose profiles (`core` and `catalog`), run `deploy/garage/setup.sh` once, and build the web app with `trunk build --release` in `apps/web`. See [docs/demo/phase-1.md](docs/demo/phase-1.md).
