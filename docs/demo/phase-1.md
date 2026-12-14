# Phase 1 demo: catalog

1. Start the engines: `docker compose -f deploy/compose.yaml --env-file .env --profile core --profile catalog up -d --wait`, then `bash deploy/garage/setup.sh`.
2. Build the web app: `cd apps/web && trunk build --release`.
3. Run `cargo run -p api` and, in a second terminal, `cargo run -p projector -- search`.
4. Open http://127.0.0.1:8080 at 360 px wide. Sign up, create a shop, add "Red roses" at ₹450 and add a photo.
5. Search "gulab": the roses card appears with its photo.
6. Rebuild the index: stop the projector and run `cargo run -p projector -- rebuild search`. The same search still finds the roses.
