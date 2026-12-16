# Mandi Phase 6 (Feeds) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Everyone has an inbox ("Your order is on its way", "New order at Sidhi Florals", "Priya wants to be friends") with an unread count, and a timeline of where their friends have ordered.

**Architecture:** A `feed` projector reads order and social events from NATS and writes two Cassandra tables, both partitioned by person with the newest row first. `notices` holds a copy for each person told. `activity` holds each sharer's orders once, under their own id; a timeline is put together when it is read. Cassandra stores ids and kinds only: names, wording and permission come from Postgres when shown.

**Tech Stack:** Cassandra 5.0.9 (Apache-2.0), `scylla` driver 1.10.

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (§6 row 3, §7.1, §7.7 privacy rules, §12 row 6, R3).

## Measured before planning (2026-12-16, this laptop)

| Cap / heap | Result |
|---|---|
| 1 GB / 384 MB | Killed for memory while starting |
| 1.25 GB / 512 MB | Ready in 13 s; 100,000 writes at 9,001 a second, no errors; 1.16 GB used; data kept after a restart |

Capped at 1.5 GB. The thirteen databases no longer fit together on this laptop, so the full test run is split in two.

## Global Constraints

- Application code is Rust. Everything is free and self-hosted.
- Cassandra is a projection, rebuilt from NATS. What someone has read is not in the event log, so Postgres owns that.
- The rules of §7.7 hold for the timeline: only friends, only while sharing, shop and time only. Stopping takes effect at once and deletes the rows.
- Nobody is ever told that an account was flagged or why an order was held.
- The API starts without the `feeds` profile; the inbox answers 503 and everything else works.
- Web: 360 px; loading, empty and error states. fmt, clippy `-D warnings`, tests on real engines.

## Rulings made in this plan (Rajiv to check)

1. **A timeline is assembled when read,** not copied to every friend when written. Then "stop sharing" deletes one person's partition, and no copies are left in other people's feeds. The cost is one small read per friend.
2. **Who is told what:** customers hear when a held order is approved, is on its way, is delivered, is cancelled or runs out. Everyone who works at a shop hears about a paid order, and about one cancelled after it was paid. People hear when someone asks to be friends and when they become friends.
3. **Entries last 90 days** and then delete themselves (Cassandra's TTL).
4. **Opening the inbox marks it all read.** There is one "read up to" time per person, not a tick for each entry.
5. **The unread count refreshes every 30 seconds,** like the other live pages, and stops counting at 99. No push notifications: those need Google's service.
6. **A new event, `social.asked`,** because until now nothing said that a friend request was sent.
7. **Someone who joins a shop doesn't get notices about orders from before they joined.**

## Review Focus

1. The same event twice, or a rebuild → each notice once, and what was read stays read. (Tasks 3, 4.)
2. Stop sharing and start again at once, before the projector has caught up → the old orders don't come back. (Task 4.)
3. Two notices in the same millisecond across a page break → neither skipped nor repeated. (Task 3.)
4. A shop's owner who orders from their own shop → one notice about a cancellation, not two. (Task 3.)
5. A rebuild of old history → nothing older than 90 days comes back, and old entries still go on time. (Task 3.)

---

### Task 1: Engine
Compose profile `feeds`: `cassandra` (9042 on 127.0.0.1, 1.5 GB, 512 MB heap). `.env.example`: `CASSANDRA_ADDR`.

### Task 2: Postgres and events
`0007_inbox.sql`: `users.inbox_seen_at`. `social.asked`, written only when a request is really sent. `pg/inbox.rs`: seen time, names for shops, people and sharers.

### Task 3: Storage and projector
`adapters::feeds::Feeds`: `connect`, `notify`, `notices(user, before, limit)`, `unread(user, since)`, `acted`, `activity(people, before, limit)`, `forget(person)`, `clear`, `ping`. Projector `feed` on `order.>` and `social.>`.
- [ ] Tests: newest first; paging across equal times; twice is once; expiry; the projector end to end with a rebuild.

### Task 4: API
`GET /inbox?before`, `GET /inbox/unread`, `POST /inbox/seen`, `GET /feed?before`.
- [ ] `apps/api/tests/inbox.rs`: an order's whole life in both inboxes, plus the Review Focus cases.

### Task 5: Web
Inbox in the menu with its count; a page with "For you" and "Friends' orders", and "Show older".

### Task 6: CI, README, demo doc, full run in two groups, self-review
