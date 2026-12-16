# Mandi Phase 5a (Intelligence) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** "birthday gift under ₹500" finds the right products, in English, Hindi or Hinglish; and a big order from someone linked to a flagged account is held for a Mandi admin instead of going straight to payment.

**Architecture:** A `vector` projector turns each product into an embedding (a small language model run in Rust with `candle`) and stores it in Qdrant. Search asks Meilisearch (words) and Qdrant (meaning) together and merges the two. For fraud, checkout writes a `customer.linked` event with keyed hashes of the address and device; a `graph` projector links accounts through them in Neo4j. Checkout asks Neo4j how far a customer is from a flagged account, and a risky big order gets the new status `held` until an admin decides.

**Tech Stack:** Qdrant v1.20.4 (`qdrant-client`), Neo4j 5.26 LTS community (`neo4rs` 0.8), `candle` 0.11, `tokenizers`, model `paraphrase-multilingual-MiniLM-L12-v2` (Apache-2.0).

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (§5 admin, §6 rows 5 and 9, §7.1, §7.4, §7.6, §12 row 5a).

## Measured before planning (2026-12-16, this laptop)

**Language models,** scored in Python on 24 made-up products. The searches and right answers are ours, so this is a guide, not a benchmark.

| Searches | Model | As typed: right product first | Common Hinglish words translated first |
|---|---|---|---|
| English and Hindi script (14) | MiniLM | 12 | 12 |
| Hinglish, first set (10) | MiniLM | 5 | 7 |
| Hinglish, new set (12) | MiniLM | 1 | 10 |
| English and Hindi script (14) | multilingual-e5-small | 11 | not tried |
| Hinglish, first set (10) | multilingual-e5-small | 5 | not tried |

MiniLM was chosen because its scores separate sense from nonsense: things we don't sell scored 0.14 to 0.34. e5 gave everything 0.80 to 0.87. About 25 ms per search on the CPU.

**Databases:** Qdrant 89 MB. Neo4j about 0.7 GB, capped at 1 GB; at 768 MB it was too tight. It found a flagged account two steps away among 20,000 customers.

## Global Constraints

- Application code is Rust. Everything is free and self-hosted; the model runs locally and no search leaves the machine.
- Qdrant and Neo4j are projections, rebuilt from NATS. Postgres owns flags and holds.
- **Neo4j never sees an address, email, name or device id,** only hashes keyed with `FRAUD_KEY`, so a leaked graph can't be turned back into people.
- Nothing is rejected automatically, and the customer is never told why an order is being checked.
- The API starts without the `intelligence` profile: search falls back to words only, and orders aren't checked.
- Only platform admins see or decide holds, and flag accounts.
- On Rajiv's laptop: plugged in, one heavy job at a time, `CARGO_BUILD_JOBS=6`.

## Rulings made in this plan (Rajiv to check)

1. **What links accounts:** the delivery address (same text, same zone), the browser (a random id in a cookie set at checkout) and the UPI id Razorpay reports. The design also lists phone numbers; Mandi has none yet.
2. **What gets checked:** Mandi has no cash on delivery, so only big spending counts: this order plus the customer's other orders in the last 24 hours reach ₹2,000. Adding up a day stops one big order being split into small ones. A flagged customer's orders are always held.
3. **Held before paying, not after.** No money is taken until an admin approves, so a rejection needs no refund. Stock stays reserved; an undecided order expires after 24 hours.
4. **An address or device shared by more than 20 accounts links nobody:** it's a hostel, an office or a shared computer, not a ring.
5. **If Neo4j is down, orders go through unchecked** and the log says so. Stopping all big sales would cost honest shops more.
6. **Prices in a search are read by rules,** not by the model: "under ₹500", "below 500", "500 se kam", "500 tak", "₹200 to ₹500".
7. **"Similar items" waits** until there is a product page to show them on.

8. **How weak a match is worth showing** was measured on 43 searches: a floor of 0.25 found something right for 41 of them. Half the searches for things nobody sells still show something close, so the page says when nothing matched the words.
9. **Cards don't link accounts,** only UPI ids do: what Razorpay reports about a card isn't unique to it.

## Review Focus

1. "gift under 500" → nothing above ₹500, from either engine. (Task 4.)
2. A search for something nobody sells → an honest "nothing found", not random products. (Task 4.)
3. An honest neighbour in the same building as a flagged account, small order → not held. (Tasks 5, 6.)
4. Approve pressed twice, or approve racing reject or expiry → one payment page at most, stock given back once. (Task 6.)
5. A held order is approved hours later → the customer still gets the full 30 minutes to pay. (Task 6.)

---

### Task 1: Engines and model
Compose profile `intelligence`: `qdrant` (6333 and 6334 on 127.0.0.1, 256 MB) and `neo4j` (7687 on 127.0.0.1, 1 GB). `deploy/models/get.sh` downloads the pinned model and checks its SHA-256. `.env.example`: `QDRANT_URL`, `NEO4J_URL`, `NEO4J_USER`, `NEO4J_PASSWORD`, `MODEL_DIR`, `FRAUD_KEY`.

### Task 2: Understanding a search (domain)
`hinglish.rs`: one glossary used both for Meilisearch's synonyms and `to_english(query)`. `budget(query) -> (rest, Budget { min, max })`.
- [ ] Unit tests first, including "500 gram atta" (not a price) and words the glossary doesn't know.

### Task 3: `crates/embed`
`Embedder::load(dir)`, `embed(&[&str]) -> Vec<[f32; 384]>`, normalised.
- [ ] Test: matches the Python reference vectors to 3 decimals for English, Hindi and Hinglish text.

### Task 4: Search by meaning
`adapters::vectors::Vectors` (Qdrant), projector `vector`, and `/search` merging both lists by reciprocal rank fusion. Results below a similarity floor are dropped.
- [ ] Tests: the demo search; the price limit on both engines; nonsense finds nothing; Qdrant off → words still work; rebuild.

### Task 5: The graph
Migration `0005`: `user_flags`, `order_holds`, status `held`, `payable_since`. Events `customer.linked`, `user.flagged`, `user.unflagged`. `adapters::graph::Graph`: `link`, `flag`, `unflag`, `steps_to_flagged(customer, traits)`. Projector `graph`.
- [ ] Tests: a ring three steps away is found, four isn't; a crowded address links nobody; unflagging clears it; events twice change nothing.

### Task 6: Holding orders
Checkout checks and holds. `GET /admin/holds`, `POST /admin/holds/{oid}/approve|reject`, `GET|POST /admin/flags`, `DELETE /admin/flags/{user}`.
- [ ] `apps/api/tests/fraud.rs`: the simulated ring is held, approved and paid, plus the Review Focus cases.

### Task 7: Web, CI, docs
Search page hints; held orders for customer, shop and admin; CI starts the profile and caches the model; README, `docs/demo/phase-5a.md`; full run and self-review.
