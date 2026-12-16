use adapters::{
    analytics::Analytics, bus::EventBus, cart::Cart, feeds::Feeds, graph::Graph,
    images::ImageStore, ledger::Ledger, live::Live, mongo::ProductRepo, pg::users,
    phones::PhoneCodes, positions::Positions, razorpay::Razorpay, search::SearchIndex,
    social::Social, telegram::Telegram, tracks::Tracks, vectors::Vectors,
};
use api::{
    AppState, Catalog, Fraud, Meaning, Money,
    config::{CatalogConfig, Config, FraudConfig, MoneyConfig},
    dispatch_once, router, sweep_payments,
};
use auth::{LoginLimiter, SessionStore};
use tracing_subscriber::EnvFilter;

const SESSION_TTL_SECS: u64 = 604_800;
const LOGIN_MAX_FAILURES: u32 = 5;
const LOGIN_WINDOW_SECS: u64 = 900;

#[tokio::main]
async fn main() {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,tower_http=debug")),
        )
        .init();

    let config = Config::from_env().unwrap_or_else(|msg| {
        eprintln!("{msg}");
        std::process::exit(1);
    });

    let pool = sqlx::PgPool::connect(&config.database_url)
        .await
        .unwrap_or_else(|e| fail("could not connect to Postgres", e));
    adapters::pg::MIGRATOR
        .run(&pool)
        .await
        .unwrap_or_else(|e| fail("database migration failed", e));

    if let Some(cmd) = std::env::args().nth(1) {
        return admin_command(&pool, &cmd).await;
    }

    let redis = redis::Client::open(config.redis_url.as_str())
        .unwrap_or_else(|e| fail("invalid REDIS_URL", e))
        .get_connection_manager()
        .await
        .unwrap_or_else(|e| fail("could not connect to Redis", e));

    let nats = match async_nats::connect(&config.nats_url).await {
        Ok(client) => Some(client),
        Err(e) => {
            tracing::warn!(error = %e, "could not connect to NATS; /health will report it down");
            None
        }
    };

    let catalog = match (&config.catalog, &nats) {
        (Some(cfg), Some(client)) => match connect_catalog(cfg, client.clone()).await {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!(error = %e, "catalog engines unreachable; catalog routes will answer 503");
                None
            }
        },
        (Some(_), None) => {
            tracing::warn!("catalog needs NATS; catalog routes will answer 503");
            None
        }
        (None, _) => {
            tracing::info!("MONGO_URL not set; catalog is off");
            None
        }
    };
    let money = match &config.money {
        Some(cfg) => match connect_money(cfg).await {
            Ok(m) => Some(m),
            Err(e) => {
                tracing::warn!(error = %e, "payments are off; money routes will answer 503");
                None
            }
        },
        None => {
            tracing::info!("TB_ADDRESS not set; payments are off");
            None
        }
    };
    let tracks = match &config.questdb_url {
        Some(url) => match Tracks::connect(url).await {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::warn!(error = %e, "QuestDB unreachable; GPS routes will answer 503");
                None
            }
        },
        None => {
            tracing::info!("QUESTDB_URL not set; GPS history is off");
            None
        }
    };
    let analytics = match &config.clickhouse {
        Some(c) => Analytics::connect(&c.url, &c.user, &c.password, &c.database)
            .await
            .inspect_err(
                |e| tracing::warn!(error = %e, "ClickHouse unreachable; sales reports are off"),
            )
            .ok(),
        None => None,
    };
    let live = match (&config.risingwave, &nats) {
        (Some((url, addr)), Some(client)) => {
            tracing::info!("connecting live views (the first time takes about 20 seconds)");
            connect_live(url, addr, client.clone())
                .await
                .inspect_err(
                    |e| tracing::warn!(error = %e, "RisingWave unreachable; live views are off"),
                )
                .ok()
        }
        _ => None,
    };
    let meaning = match &config.meaning {
        Some((url, dir)) => connect_meaning(url, dir)
            .await
            .inspect_err(|e| tracing::warn!(error = %e, "search by meaning is off"))
            .ok(),
        None => None,
    };
    let fraud = match &config.fraud {
        Some(cfg) => connect_fraud(cfg)
            .await
            .inspect_err(|e| tracing::warn!(error = %e, "fraud checks are off"))
            .ok(),
        None => None,
    };
    let social = match &config.fraud {
        Some(cfg) => connect_social(cfg)
            .await
            .inspect_err(|e| tracing::warn!(error = %e, "friends' picks are off"))
            .ok(),
        None => None,
    };
    let phones = PhoneCodes::new(redis.clone(), "phones");
    let telegram = match &config.telegram {
        Some((base, token)) => match Telegram::connect(base, token).await {
            Ok(bot) => {
                let name = bot.username.clone();
                tracing::info!(bot = name, "verifying phone numbers on Telegram");
                tokio::spawn(run_bot(bot, phones.clone()));
                Some(name)
            }
            Err(e) => {
                tracing::warn!(error = %e, "Telegram unreachable; phone numbers can't be verified");
                None
            }
        },
        None => {
            tracing::info!("TELEGRAM_BOT_TOKEN not set; phone numbers can't be verified");
            None
        }
    };
    let feeds = match &config.cassandra_addr {
        Some(addr) => connect_feeds(addr)
            .await
            .inspect_err(|e| tracing::warn!(error = %e, "Cassandra unreachable; inboxes are off"))
            .ok(),
        None => None,
    };
    let web_dist = config
        .web_dist
        .clone()
        .filter(|d| d.join("index.html").is_file());
    if web_dist.is_none() {
        tracing::info!("no built web app found (run `trunk build --release` in apps/web)");
    }

    let state = AppState {
        pool,
        sessions: SessionStore::new(redis.clone(), SESSION_TTL_SECS),
        limiter: LoginLimiter::new(redis.clone(), LOGIN_MAX_FAILURES, LOGIN_WINDOW_SECS),
        cart: Cart::new(redis.clone()),
        positions: Positions::new(redis, "riders"),
        tracks,
        nats,
        cookie_secure: config.cookie_secure,
        catalog,
        money,
        analytics,
        live,
        meaning,
        fraud,
        phones,
        telegram,
        social,
        feeds,
        web_dist,
    };

    // Finds missed payments, expires unpaid orders and sends refunds.
    let sweep_state = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            sweep_payments(&sweep_state).await;
        }
    });

    // Offers paid orders to the nearest free riders.
    let dispatch_state = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if let Err(e) = dispatch_once(&dispatch_state).await {
                tracing::warn!(error = %e, "dispatch pass failed");
            }
        }
    });

    let listener = tokio::net::TcpListener::bind(&config.bind_addr)
        .await
        .unwrap_or_else(|e| fail(&format!("could not listen on {}", config.bind_addr), e));
    tracing::info!("Mandi API listening on http://{}", config.bind_addr);
    axum::serve(listener, router(state))
        .await
        .unwrap_or_else(|e| fail("server stopped", e));
}

/// `api make-admin <email>`: lets an existing user manage delivery zones.
async fn admin_command(pool: &sqlx::PgPool, cmd: &str) {
    let email = std::env::args()
        .nth(2)
        .and_then(|e| domain::Email::parse(&e).ok());
    match (cmd, email) {
        ("make-admin", Some(email)) => match users::make_admin(pool, &email).await {
            Ok(true) => println!("{} is now a Mandi admin.", email.as_str()),
            Ok(false) => fail("no Mandi account uses", email.as_str()),
            Err(e) => fail("could not update the user", e),
        },
        _ => {
            eprintln!("usage: api [make-admin <email>]");
            std::process::exit(2);
        }
    }
}

fn fail(what: &str, err: impl std::fmt::Display) -> ! {
    eprintln!("{what}: {err}");
    std::process::exit(1);
}

/// Loads the language model (about 500 MB of memory) and connects Qdrant.
async fn connect_meaning(url: &str, dir: &std::path::Path) -> anyhow::Result<Meaning> {
    let vectors = Vectors::connect(url, "products", embed::SIZE).await?;
    let dir = dir.to_owned();
    let embedder = tokio::task::spawn_blocking(move || embed::Embedder::load(&dir)).await??;
    Ok(Meaning {
        vectors,
        embedder: std::sync::Arc::new(embedder),
    })
}

async fn connect_fraud(cfg: &FraudConfig) -> anyhow::Result<Fraud> {
    let key = cfg.key.trim();
    if key.len() < 32 || key.chars().all(|c| c == '0') {
        anyhow::bail!("FRAUD_KEY must be 64 random hex characters");
    }
    let graph = Graph::connect(&cfg.url, &cfg.user, &cfg.password, "mandi");
    let graph = tokio::time::timeout(std::time::Duration::from_secs(10), graph).await??;
    Ok(Fraud {
        graph,
        key: key.to_owned(),
    })
}

async fn connect_social(cfg: &FraudConfig) -> anyhow::Result<Social> {
    let social = Social::connect(&cfg.url, &cfg.user, &cfg.password, "mandi-social");
    tokio::time::timeout(std::time::Duration::from_secs(10), social).await?
}

async fn connect_feeds(addr: &str) -> anyhow::Result<std::sync::Arc<Feeds>> {
    let feeds = Feeds::connect(addr, "mandi");
    let feeds = tokio::time::timeout(std::time::Duration::from_secs(30), feeds).await??;
    Ok(std::sync::Arc::new(feeds))
}

/// Answers the bot's messages for as long as the API runs.
async fn run_bot(bot: Telegram, codes: PhoneCodes) {
    let mut offset = 0;
    loop {
        match bot.poll(&codes, offset).await {
            Ok(next) => offset = next,
            Err(e) => {
                tracing::warn!(error = %e, "Telegram poll failed");
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    }
}

/// Connects RisingWave and creates its views if needed. Gives up after a
/// while, so a stuck engine can't stop the API from starting.
async fn connect_live(url: &str, addr: &str, nats: async_nats::Client) -> anyhow::Result<Live> {
    let bus = EventBus::connect(nats, "mandi").await?;
    let (stream, prefix) = (bus.stream_name(), bus.prefix());
    let connect = Live::connect(url, addr, stream, prefix, "live");
    tokio::time::timeout(std::time::Duration::from_secs(90), connect).await?
}

/// Connects MongoDB, Garage, Meilisearch and the event stream.
async fn connect_catalog(cfg: &CatalogConfig, nats: async_nats::Client) -> anyhow::Result<Catalog> {
    let mongo = mongodb::Client::with_uri_str(&cfg.mongo_url).await?;
    let products = ProductRepo::new(mongo.database(&cfg.mongo_db));
    products.ping().await?;
    products.ensure_indexes().await?;
    let images = ImageStore::new(
        &cfg.s3_endpoint,
        &cfg.s3_region,
        &cfg.s3_bucket,
        &cfg.s3_access_key_id,
        &cfg.s3_secret_access_key,
        None,
    )?;
    images.ping().await?;
    let search = SearchIndex::new(&cfg.meili_url, &cfg.meili_master_key, "products")?;
    search.configure().await?;
    let bus = EventBus::connect(nats, "mandi").await?;
    Ok(Catalog {
        products,
        images,
        search,
        bus,
    })
}

/// Connects TigerBeetle and sets up the Razorpay client (test mode).
async fn connect_money(cfg: &MoneyConfig) -> anyhow::Result<Money> {
    let (Some(key_id), Some(key_secret)) = (&cfg.razorpay_key_id, &cfg.razorpay_key_secret) else {
        anyhow::bail!("RAZORPAY_KEY_ID and RAZORPAY_KEY_SECRET (test mode) are not set");
    };
    if !key_id.starts_with("rzp_test_") {
        anyhow::bail!("RAZORPAY_KEY_ID must be a test-mode key (rzp_test_...)");
    }
    let ledger = Ledger::connect(&cfg.tb_address)?;
    tokio::time::timeout(std::time::Duration::from_secs(5), ledger.ping())
        .await
        .map_err(|_| anyhow::anyhow!("TigerBeetle at {} did not answer", cfg.tb_address))??;
    if cfg.razorpay_webhook_secret.is_none() {
        tracing::info!(
            "RAZORPAY_WEBHOOK_SECRET not set; webhooks are refused (the browser callback still works)"
        );
    }
    Ok(Money {
        ledger,
        razorpay: Razorpay::new(&cfg.razorpay_api_base, key_id, key_secret),
        key_secret: key_secret.clone(),
        webhook_secret: cfg.razorpay_webhook_secret.clone().unwrap_or_default(),
        public_url: cfg.public_url.trim_end_matches('/').to_owned(),
    })
}
