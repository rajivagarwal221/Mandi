# Mandi Phase 5b (Social) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** People add friends by email or from their phone's contacts, choose whether to share where they order, and see "Priya and 2 other friends ordered from Aahar Kitchen" on the home page. A shop can be shared to WhatsApp. There is a customer Android app.

**Architecture:** Postgres owns friendships, verified phones and every consent. Changes become `social.*` events, which a `social` projector writes to Neo4j as people, shops and who ordered where. `/picks` asks Neo4j, then checks every name against Postgres before showing it. A Telegram bot run by the API verifies phone numbers for free. The Android app is a Tauri shell that shows Mandi's own web pages and lends them three phone features written in Rust over JNI: contacts, the share sheet and opening Telegram.

**Tech Stack:** Neo4j (already running), Redis (codes, daily limits), Telegram Bot API over `reqwest`, Tauri 2.13 + `jni` 0.21. No new engine.

**Spec:** `docs/superpowers/specs/2026-12-14-mandi-polyglot-design.md` (§5 item 6, §7.7, §12 row 5b, R6, R7).

## Settled before planning (2026-12-16)

- **R6, contacts from Rust:** works. On an Android 17 emulator the app was refused contacts cleanly before permission, showed Android's question, read all three test contacts once allowed, and opened the share sheet. A page from another address (as Razorpay's is) was refused all of it.
- **R7, free phone verification:** a Telegram bot. The person taps "share my number" and Telegram sends the number their account is registered with. No cost, no business account, and long polling means no public address is needed. The others cost money: Firebase lists $0.07 per SMS to India, and WhatsApp's API charges for service messages beyond a monthly allowance since October 2026.

## Global Constraints

- Application code is Rust; no Kotlin of ours. Everything is free.
- Raw contact numbers never leave the phone. The server never stores or logs an uploaded hash, a phone code, or the bot's token.
- "Share my orders" and "let contacts find me" are off until the person says yes; each yes and no is recorded with its time (DPDP Act 2023).
- Friends see a shop's name and when, never items, amounts or addresses. Orders delivered while sharing was off are never shown, even if it is switched on later.
- People who aren't friends are never named. "Popular in your circle" needs at least 3 different people.
- Asking by email always gets the same answer, whether or not the account exists.
- The API starts without Neo4j or the bot; only picks or phone verification go off.
- On Rajiv's laptop: the emulator never runs with Docker, and always with the memory watchdog.

## Rulings made in this plan (Rajiv to check)

1. **The app shows the web pages** rather than having screens of its own. Shopping, paying and tracking work from day one and nothing is written twice. The cost: without a connection it can only say so.
2. **Orders are shared through their own event,** `social.ordered`, written at delivery only if the person is sharing. The design put a flag on `order.delivered`; this way no event about a non-sharer exists at all.
3. **A separate `social` projector and graph space,** so rebuilding the fraud graph can't erase friendships, or the other way round.
4. **The bot gives a code that you type into Mandi.** Someone who tricks you into opening the bot still can't link your number to their account without it.
5. **A number belongs to whoever proved it last.** Indian numbers get reissued.
6. **People need a name** before adding friends. The person you ask sees your name and email; friends see only your name.
7. **A declined request** stays quiet for 30 days. The sender isn't told.
8. **Limits per person per day:** 3 contact matches of up to 2,000 numbers (from the design) and 20 friend requests.
9. **Picks are limited to shops in the zone of your last order.** If you haven't ordered yet, you see them all.
10. **`user.deleted` waits:** Mandi has no "delete my account" yet. That needs its own piece of work, and the law will require it before real users.

## Review Focus

1. Sharing switched off → your picks vanish for friends at once, even if the projector is behind or down. (Task 4.)
2. Someone forwards another person's contact card to the bot, or has a foreign number that looks Indian → refused. (Task 3.)
3. Two people ask each other at the same moment → one friendship, no request left over. (Task 2.)
4. Someone guesses codes, or uploads every number in India → cut off. (Task 4.)
5. Two friends-of-friends ordered from a shop → not shown; a third → shown without names. (Task 4.)

---

### Task 1: Phone numbers (domain)
`Phone::parse`, `hash`, `masked`. Done with the spike.

### Task 2: Postgres
`0006_social.sql`: users gain `display_name`, `phone`, `discoverable`, `share_orders`; `consents`; `friend_requests`; `friendships`. `pg/social.rs`. Events `social.befriended`, `social.unfriended`, `social.sharing`, `social.ordered`.
- [ ] Tests: request, accept, decline, unfriend; both ask at once; delivery writes `social.ordered` only while sharing.

### Task 3: Graph and bot
`adapters::social::Social` (Neo4j), projector `social`, `adapters::phones::PhoneCodes` (Redis), `adapters::telegram::Telegram`.
- [ ] Tests: friends' and circle's shops; stopping sharing; rebuild; the bot against a local fake, including forwarded cards and foreign numbers.

### Task 4: API
`GET /friends`, `GET /picks`, `PUT /me/name`, `PUT /me/sharing`, `PUT /me/discoverable`, `POST|DELETE /me/phone`, `POST /friends/match`, `POST /friends/requests`, `POST /friends/requests/{uid}/accept|decline`, `DELETE /friends/{uid}`.
- [ ] `apps/api/tests/social.rs`: the phase demo end to end, plus the Review Focus cases.

### Task 5: Web
Friends page, picks on the home page, Share button on the shop page.

### Task 6: Customer app
`apps/customer`: finish the spike (hashes not numbers, Telegram, icon, a page for when Mandi can't be reached).
- [ ] On the emulator: deny, allow, match, share.

### Task 7: CI, README, demo doc, full run, self-review

## Found while building (2026-12-16)

- After "Don't allow", the page kept saying "Looking…": a web page doesn't reliably get its focus back on Android. The app now asks Android whether its question is still showing.
- Adding one match reloaded the page and lost the rest, and looking again is limited to 3 a day. Matches now survive a reload.
- Telegram often leaves the "+" off numbers, so a Singapore number could pass for an Indian one. The bot puts it back before checking.
- The rider app from Phase 3 had Tauri's default icon. Both apps now have their own.
