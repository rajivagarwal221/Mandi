# Phase 5b demo: contacts become friends, friends' orders become picks

You need the Phase 5a setup. Of the `intelligence` profile, this demo uses only Neo4j.

## The Telegram bot (free, once)

1. In Telegram, message **@BotFather**, send `/newbot`, and choose a name and a username.
2. Put the token it gives you in your `.env` as `TELEGRAM_BOT_TOKEN`. Treat it like a password.

Without it everything works except verifying phone numbers, so friends can be added by email but not found through contacts.

## Run it

3. Start the engines without the ones this demo doesn't need:

   ```powershell
   docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog --profile money up -d --wait
   ```

   ```powershell
   docker compose -f deploy/compose.yaml --env-file .env --profile intelligence up -d --wait neo4j
   ```

4. Build the web app: `cd apps/web && trunk build --release`.
5. In separate terminals, run `cargo run -p api`, `cargo run -p relay` and `cargo run -p projector -- social`.

## The demo

6. As two friends, sign up, open **Friends** and enter a name. Verify each phone number: open the bot, tap **Share my number**, and type the code into Mandi with **Let people who have my number find me** ticked. Then tap **Share with friends**.
7. On your phone, install the customer app ([apps/customer/README.md](../../apps/customer/README.md)), with both friends in your contacts. Sign up, open **Friends**, and tap **Look in my contacts**. Both are suggested. Tap **Add** on each.
8. As each friend, accept the request, then order something and have the shop deliver it.
9. Back on your phone, the home page shows the shop under **From your friends**.
10. Open the shop and tap **Share this shop** to send it on WhatsApp.

Try also: a friend taps **Stop sharing**, and their orders disappear from your home page at once.

Links to a shop only open for other people once Mandi is hosted somewhere; on your laptop they point at `127.0.0.1`.
