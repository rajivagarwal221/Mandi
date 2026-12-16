# Phase 5a demo: search by meaning, and a fraud ring gets held

You need the Phase 4 setup, plus the Phase 5a lines from `.env.example` in your `.env`. Make up your own `NEO4J_PASSWORD` (8 characters or more). For `FRAUD_KEY`, use 64 random hex characters:

```powershell
$b = New-Object byte[] 32; [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($b); -join ($b | ForEach-Object { '{0:x2}' -f $_ })
```

1. Get the language model once, in Git Bash: `bash deploy/models/get.sh` (480 MB).
2. Start the engines. You can leave out the `insight` profile to save memory:

   ```powershell
   docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog --profile money --profile delivery --profile intelligence up -d --wait
   ```

3. Build the web app: `cd apps/web && trunk build --release`.
4. In separate terminals, run `cargo run -p api`, `cargo run -p relay`, `cargo run -p projector -- search`, `cargo run -p projector -- vector` and `cargo run -p projector -- graph`. The API and the `vector` projector each load the model, about 500 MB.

## Search

5. Add a few products to a shop: a teddy bear at ₹399, a photo mug at ₹299, a cake at ₹650 and an umbrella at ₹450.
6. Search "birthday gift under ₹500", then "500 se kam janamdin ka tohfa". Both find the teddy and the mug, and leave out the cake, which costs too much.
7. Search "baarish ke liye chhata": the umbrella comes first.

Products added before Phase 5a appear after `cargo run -p projector -- rebuild vector`.

## Fraud

8. Make yourself an admin: `cargo run -p api -- make-admin you@example.com`.
9. In the same browser, sign up as two different customers and place one small order each. They now share a device.
10. As the admin, open http://127.0.0.1:8080/admin and flag the first customer.
11. As the second customer, order ₹2,000 or more. It says **We're checking this order**, and there is nothing to pay.
12. As the admin, the order is listed under **Orders to check**, with the reason. Approve it, and the customer can pay. Reject it, and the stock goes back.
