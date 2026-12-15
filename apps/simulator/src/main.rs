//! `simulator seed` adds delivery zones; `simulator riders` runs pretend
//! riders against a local API until you press Ctrl+C; `simulator sales` makes
//! up past sales for a shop's reports.

use std::time::Duration;

use adapters::{
    analytics::Analytics,
    pg::{MIGRATOR, RepoError, orders, zones},
};
use anyhow::{Context, bail};
use domain::{LatLon, ShopId};
use rand::{RngExt, SeedableRng, rngs::StdRng};
use reqwest::{Client, RequestBuilder, StatusCode, header};
use serde::Deserialize;
use serde_json::{Value, json};
use simulator::{Job, Move, ZONES, decide, past_sales, ride};

const USAGE: &str = "usage: simulator seed\n       simulator riders [--count N] [--speed X]\n       simulator sales --shop ID [--days N]";
const TICK: Duration = Duration::from_secs(2);
/// About 22 km/h, a scooter in Mumbai traffic.
const METRES_PER_SEC: f64 = 6.0;
/// Pretend riders' password. Harmless: the simulator only talks to this machine.
const PASSWORD: &str = "simulated-rider";
const SEED: u64 = 2026;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = dotenvy::dotenv();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("seed") if args.len() == 1 => seed().await,
        Some("sales") => {
            let (mut shop, mut days) = (None, 30);
            for pair in args[1..].chunks(2) {
                match pair {
                    [name, v] if name == "--shop" => shop = Some(ShopId(v.parse().context(USAGE)?)),
                    [name, v] if name == "--days" => days = v.parse().context(USAGE)?,
                    _ => bail!(USAGE),
                }
            }
            sales(shop.context(USAGE)?, days).await
        }
        Some("riders") => {
            let (count, speed) = options(&args[1..])?;
            riders(count, speed).await
        }
        _ => bail!(USAGE),
    }
}

fn options(args: &[String]) -> anyhow::Result<(usize, f64)> {
    let (mut count, mut speed) = (6, 1.0);
    for pair in args.chunks(2) {
        match pair {
            [name, v] if name == "--count" => count = v.parse().context(USAGE)?,
            [name, v] if name == "--speed" => speed = v.parse().context(USAGE)?,
            _ => bail!(USAGE),
        }
    }
    if !(1..=50).contains(&count) || !(0.1..=50.0).contains(&speed) {
        bail!("--count must be 1 to 50 and --speed 0.1 to 50");
    }
    Ok((count, speed))
}

async fn seed() -> anyhow::Result<()> {
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    MIGRATOR.run(&pool).await?;
    for (name, corners) in ZONES {
        let ring = corners
            .iter()
            .map(|&(lat, lon)| LatLon::new(lat, lon))
            .collect::<Result<Vec<_>, _>>()?;
        match zones::create(&pool, name, &ring).await {
            Ok(_) => println!("added zone {name}"),
            Err(RepoError::ZoneExists) => println!("zone {name} is already there"),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Writes made-up sales straight to ClickHouse, not to the event log: that is
/// Mandi's permanent history. `projector rebuild analytics` removes them.
async fn sales(shop: ShopId, days: u32) -> anyhow::Result<()> {
    if !(1..=92).contains(&days) {
        bail!("--days must be 1 to 92");
    }
    let var = |k: &str| std::env::var(k).with_context(|| format!("{k} must be set"));
    let url = var("CLICKHOUSE_URL")?;
    if !is_local(&url)? {
        bail!("the simulator only writes to this machine, not {url}");
    }
    let pool = sqlx::PgPool::connect(&var("DATABASE_URL")?).await?;
    let areas: Vec<_> = zones::list(&pool).await?.iter().map(|z| z.id).collect();
    let (user, password) = (var("CLICKHOUSE_USER")?, var("CLICKHOUSE_PASSWORD")?);
    let db = Analytics::connect(&url, &user, &password, &var("CLICKHOUSE_DB")?).await?;
    let made_up = past_sales(shop, &areas, days, chrono::Utc::now(), SEED);
    db.record_all(&made_up).await?;
    println!("added {} made-up sales over {days} days", made_up.len());
    println!("to remove them: cargo run -p projector -- rebuild analytics");
    Ok(())
}

fn is_local(url: &str) -> anyhow::Result<bool> {
    let url = reqwest::Url::parse(url)?;
    let host = url.host_str().unwrap_or_default();
    Ok(matches!(host, "127.0.0.1" | "localhost" | "[::1]"))
}

async fn riders(count: usize, speed: f64) -> anyhow::Result<()> {
    let base = std::env::var("SIM_API_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".to_owned());
    if !is_local(&base)? {
        bail!("the simulator only runs against this machine, not {base}");
    }
    // Pretend customers read their code out; here that means looking it up in
    // the local database.
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    let http = Client::builder().timeout(Duration::from_secs(10)).build()?;
    let mut all = Vec::new();
    for n in 0..count {
        let rider = Rider::start(http.clone(), pool.clone(), &base, n, speed).await?;
        println!("{} is on duty in {}", rider.name, ZONES[n % ZONES.len()].0);
        all.push(tokio::spawn(rider.run()));
    }
    println!("{count} riders are moving. Press Ctrl+C to stop.");
    for task in all {
        task.await?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Me {
    job: Option<Job>,
}

struct Rider {
    http: Client,
    pool: sqlx::PgPool,
    base: String,
    token: String,
    name: String,
    home: LatLon,
    at: LatLon,
    target: LatLon,
    stride: f64,
    rng: StdRng,
}

impl Rider {
    /// Logs in (or signs up), goes on duty and stands near a zone's middle.
    async fn start(
        http: Client,
        pool: sqlx::PgPool,
        base: &str,
        n: usize,
        speed: f64,
    ) -> anyhow::Result<Rider> {
        let creds = json!({ "email": format!("rider{n}@sim.example.com"), "password": PASSWORD });
        let mut res = http
            .post(format!("{base}/auth/signup"))
            .json(&creds)
            .send()
            .await
            .with_context(|| format!("is the API running at {base}?"))?;
        if res.status() == StatusCode::CONFLICT {
            res = http
                .post(format!("{base}/auth/login"))
                .json(&creds)
                .send()
                .await?;
        }
        if !res.status().is_success() {
            bail!("rider {n} could not log in: {}", res.text().await?);
        }
        let token = res
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("mandi_session="))
            .and_then(|v| v.split(';').next())
            .context("the API sent no session")?
            .to_owned();

        let corners = ZONES[n % ZONES.len()].1;
        let k = corners.len() as f64;
        let home = LatLon::new(
            corners.iter().map(|c| c.0).sum::<f64>() / k,
            corners.iter().map(|c| c.1).sum::<f64>() / k,
        )?;
        let mut rider = Rider {
            http,
            pool,
            base: base.to_owned(),
            token,
            name: format!("Sim Rider {}", n + 1),
            home,
            at: home,
            target: home,
            stride: METRES_PER_SEC * speed * TICK.as_secs_f64(),
            rng: StdRng::seed_from_u64(SEED + n as u64),
        };
        rider.at = rider.somewhere_near();
        let name = json!({ "name": rider.name });
        rider
            .send(rider.http.post(rider.url("/riders/me")).json(&name))
            .await?;
        rider
            .send(
                rider
                    .http
                    .put(rider.url("/riders/me/duty"))
                    .json(&json!({ "on": true })),
            )
            .await?;
        Ok(rider)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    async fn send(&self, req: RequestBuilder) -> anyhow::Result<Value> {
        let res = req.bearer_auth(&self.token).send().await?;
        let ok = res.status().is_success();
        let body: Value = res.json().await?;
        if !ok {
            bail!("{}", body["message"].as_str().unwrap_or("request refused"));
        }
        Ok(body)
    }

    /// A random point within roughly 700 m of the rider's patch.
    fn somewhere_near(&mut self) -> LatLon {
        let (dy, dx) = (
            self.rng.random_range(-0.006..0.006),
            self.rng.random_range(-0.006..0.006),
        );
        LatLon::new(self.home.lat() + dy, self.home.lon() + dx).unwrap_or(self.home)
    }

    async fn run(mut self) {
        let mut tick = tokio::time::interval(TICK);
        loop {
            tick.tick().await;
            if let Err(e) = self.turn().await {
                eprintln!("{}: {e:#}", self.name);
            }
        }
    }

    /// One tick: report where we are, see what we're doing, then do it.
    async fn turn(&mut self) -> anyhow::Result<()> {
        let ping = json!({ "pings": [{
            "at": chrono::Utc::now(), "lat": self.at.lat(), "lon": self.at.lon(), "accuracy_m": 5.0,
        }]});
        self.send(self.http.post(self.url("/riders/me/pings")).json(&ping))
            .await?;
        let me: Me =
            serde_json::from_value(self.send(self.http.get(self.url("/riders/me"))).await?)?;
        match decide(me.job.as_ref(), self.at) {
            Move::Step(order, step) => {
                let path = format!("/deliveries/{}/{step}", order.0);
                let code = orders::delivery_code(&self.pool, order).await?;
                let body = json!({ "code": code.unwrap_or_default() });
                self.send(self.http.post(self.url(&path)).json(&body))
                    .await?;
                println!("{}: {step} {}", self.name, &order.0.to_string()[..8]);
            }
            Move::Towards(p) => self.at = ride(self.at, p, self.stride),
            Move::Wander => {
                if self.at == self.target {
                    self.target = self.somewhere_near();
                }
                self.at = ride(self.at, self.target, self.stride);
            }
        }
        Ok(())
    }
}
