# Phase 2 demo: order, pay, see the ledger

You need Razorpay **test-mode** keys (free; Razorpay dashboard → switch to Test Mode → API Keys). Put them in `.env` as `RAZORPAY_KEY_ID` (starts `rzp_test_`) and `RAZORPAY_KEY_SECRET`. No real money moves in test mode.

1. Start the engines: `docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog --profile money up -d --wait`, then `bash deploy/garage/setup.sh` (once).
2. Build the web app: `cd apps/web && trunk build --release`.
3. Run `cargo run -p api`, and in other terminals `cargo run -p projector -- search` and `cargo run -p relay`.
4. Open http://127.0.0.1:8080 at 360 px wide. As the owner: create a shop, add "Red roses" at ₹450, and set stock to 5 on its card.
5. Log out and sign up as a customer. Search "gulab", tap **Open shop**, add two roses, tap **Pay with Razorpay**. The cart shows ₹900 + ₹30 delivery = ₹930.
6. On Razorpay's test page, pay with test card `4111 1111 1111 1111`, any future expiry, any CVV (or UPI `success@razorpay`). You land back on the order: **Paid**.
7. Log in as the owner and open the shop: **Held ₹810** (₹900 minus 10% commission). Tap **Mark delivered**: **Earned ₹810**.
8. Place another order, pay, then tap **Cancel and refund** on it: the held amount drops back and Razorpay's test dashboard shows the refund. Stock returns.

Unpaid orders expire after 30 minutes and give their stock back. A payment that arrives after an order was cancelled or expired is refunded automatically, once.

Webhooks (optional): the browser redirect already confirms payments on localhost. To also receive `payment_link.paid` webhooks, expose `/webhooks/razorpay` through a tunnel, add it in Razorpay's test dashboard and set `RAZORPAY_WEBHOOK_SECRET`.
