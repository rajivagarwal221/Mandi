# Mandi Phase 7 (Offline) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Windows app for shop counters that keeps selling and counting stock with no internet, then catches up by itself. Two counters that counted offline end up with one merged count.

**Architecture:** `crates/pos-core` holds everything the app does: a SQLite queue of sales, a copy of the product list, the count, and the calls to the API. `apps/pos` is a thin Tauri window over it. The count is an Automerge document (`crates/stockcount`, shared with the API); the API merges each counter's copy and keeps the result in Garage. Finishing a count writes to Postgres, which still owns stock.

**Tech Stack:** automerge 0.12, rusqlite 0.39, Tauri 2.13, Leptos 0.8.

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (§5 flow 5, §6 row 14, §7.8, §8, §12 row 7).

## Measured before planning (2026-12-16)

| Question | Result |
|---|---|
| Two offline counters each create a nested entry for the same product | One counter's numbers are lost (1 of 2 survives) |
| One flat entry per product and counter | Both survive; merging twice changes nothing |
| Size | 1,500 entries: 5 KB; after 2,000 more edits: 12 KB |
| Corrupted files | Refused or read as a valid document; no panics |

So the document is flat: `"<product>/<counter>" → "<quantity>@<time>"`. Only one counter ever writes a given entry.

## Global Constraints

- Application code is Rust. No new engines and nothing paid.
- Postgres owns stock. The app's copy is only for showing.
- A sale is never lost and never recorded twice. Its id is made on the counter.
- Access is checked by the API: only people who may manage the shop's orders.
- The app works with the network gone, the API stopped, or the session expired.
- fmt, clippy `-D warnings`, tests on real engines.

## Rulings made in this plan (Rajiv to check)

1. **A counter sale is always accepted,** even if Mandi thought the shelf was empty: the customer has already left with it. Stock stops at 0 and the app says what came up short.
2. **What a finished count sets:** the number counted, minus items still on the shelf but reserved by online orders, minus counter sales made after counting. Otherwise stock would be too high.
3. **A sale from before a count doesn't lower stock when it arrives late:** the count already saw the gap on the shelf. `inventory.counted_at` records this. Setting stock by hand on the website counts as a count.
4. **Only products somebody counted change.**
5. **Plain HTTP every few seconds, not a WebSocket** as §7.8 said. The copies are a few KB and merging twice is harmless, so a permanent connection adds only ways to fail.
6. **Entries sent after a count was finished are not used,** and the app names those products.
7. **An expired session doesn't stop selling;** logging out on purpose does.
8. **No refunds or undo at the counter,** no receipts, and the sales reports stay online-only. The shop page shows counter takings separately.
9. The app corrects for a wrong computer clock using the API's time.
10. The price recorded is the one the counter knew. Offline it can be older than the website's, but it is what the customer paid.
11. No event for counter sales: nothing would read it yet.

## Review Focus

1. The reply is lost after the API saved a sale → sent again, recorded once, stock lowered once. (Tasks 2, 3.)
2. Two counters sync at the same instant → neither's entries are lost. (Task 2.)
3. An entry is typed while a sync is in flight → kept. (Task 3.)
4. An online order or cancellation races with finishing a count → stock is still right. (Task 2.)
5. One broken sale in the queue → the others still go through. (Tasks 2, 3.)

---

### Task 1: `crates/stockcount`
`Count::{new, load, save, set, entries, merge}`; `Entry { product, counter, qty, at }`. `load` refuses anything that isn't a count.
- [ ] Tests: merge of two offline counters, corrections, rubbish refused.

### Task 2: Postgres and API
Migration `0008_counter.sql`; `pg/counter.rs`; `POST|GET /shops/{id}/pos/sales`, `POST /shops/{id}/pos/count`, `POST /shops/{id}/pos/count/{cid}/finish`.
- [ ] `apps/api/tests/pos.rs`, including the Review Focus cases.

### Task 3: `crates/pos-core`
SQLite storage, selling, counting and syncing against the real API in tests, with the network cut.

### Task 4: `apps/pos`
Tauri window: log in, choose a shop, Sell, Count, Today. Own workspace, like the rider app.

### Task 5: Web
"Counter sales" on the shop page.

### Task 6: Demo with two counters, CI, README, demo doc, full run, self-review
