-- Install the extensions once in template1, which every new database is copied from.
-- Without this, each test database (`#[sqlx::test]` makes one per test) runs
-- `create extension postgis` itself; 18 of those at once exceeded the container's
-- memory limit and Postgres was OOM-killed.
\connect template1
create extension if not exists postgis;
create extension if not exists vector;
