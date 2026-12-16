use std::path::PathBuf;

/// Settings read from the environment (or `.env`) at startup.
#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub redis_url: String,
    pub nats_url: String,
    pub bind_addr: String,
    pub cookie_secure: bool,
    /// Present when `MONGO_URL` is set (the `catalog` profile is in use).
    pub catalog: Option<CatalogConfig>,
    /// Present when `TB_ADDRESS` is set (the `money` profile is in use).
    pub money: Option<MoneyConfig>,
    /// Set when the `delivery` profile is in use.
    pub questdb_url: Option<String>,
    /// Present when `CLICKHOUSE_URL` is set (the `insight` profile is in use).
    pub clickhouse: Option<ClickhouseConfig>,
    /// RisingWave, and NATS's address as RisingWave sees it.
    pub risingwave: Option<(String, String)>,
    /// Qdrant, and the folder with the language model.
    pub meaning: Option<(String, PathBuf)>,
    /// Present when `NEO4J_URL` is set.
    pub fraud: Option<FraudConfig>,
    /// Set when the `feeds` profile is in use.
    pub cassandra_addr: Option<String>,
    /// The Telegram bot that verifies phone numbers: its API's address and
    /// its token.
    pub telegram: Option<(String, String)>,
    /// Folder holding the built web app; served only if it exists.
    pub web_dist: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct CatalogConfig {
    pub mongo_url: String,
    pub mongo_db: String,
    pub meili_url: String,
    pub meili_master_key: String,
    pub s3_endpoint: String,
    pub s3_region: String,
    pub s3_bucket: String,
    pub s3_access_key_id: String,
    pub s3_secret_access_key: String,
}

#[derive(Debug, Clone)]
pub struct MoneyConfig {
    pub tb_address: String,
    pub razorpay_api_base: String,
    /// Test-mode keys; payments stay off until both are set.
    pub razorpay_key_id: Option<String>,
    pub razorpay_key_secret: Option<String>,
    pub razorpay_webhook_secret: Option<String>,
    pub public_url: String,
}

#[derive(Debug, Clone)]
pub struct FraudConfig {
    pub url: String,
    pub user: String,
    pub password: String,
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct ClickhouseConfig {
    pub url: String,
    pub user: String,
    pub password: String,
    pub database: String,
}

fn var(name: &str) -> Result<String, String> {
    std::env::var(name)
        .map_err(|_| format!("missing environment variable {name} (copy .env.example to .env)"))
}

impl Config {
    pub fn from_env() -> Result<Config, String> {
        let cookie_secure = match var("COOKIE_SECURE")?.as_str() {
            "true" => true,
            "false" => false,
            other => {
                return Err(format!(
                    "COOKIE_SECURE must be true or false, got {other:?}"
                ));
            }
        };
        let catalog = match std::env::var("MONGO_URL") {
            Ok(mongo_url) => Some(CatalogConfig {
                mongo_url,
                mongo_db: var("MONGO_DB")?,
                meili_url: var("MEILI_URL")?,
                meili_master_key: var("MEILI_MASTER_KEY")?,
                s3_endpoint: var("S3_ENDPOINT")?,
                s3_region: var("S3_REGION")?,
                s3_bucket: var("S3_BUCKET")?,
                s3_access_key_id: var("S3_ACCESS_KEY_ID")?,
                s3_secret_access_key: var("S3_SECRET_ACCESS_KEY")?,
            }),
            Err(_) => None,
        };
        let bind_addr = var("BIND_ADDR")?;
        let opt = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let money = opt("TB_ADDRESS").map(|tb_address| MoneyConfig {
            tb_address,
            razorpay_api_base: opt("RAZORPAY_API_BASE")
                .unwrap_or_else(|| "https://api.razorpay.com".to_owned()),
            razorpay_key_id: opt("RAZORPAY_KEY_ID"),
            razorpay_key_secret: opt("RAZORPAY_KEY_SECRET"),
            razorpay_webhook_secret: opt("RAZORPAY_WEBHOOK_SECRET"),
            public_url: opt("PUBLIC_URL").unwrap_or_else(|| format!("http://{bind_addr}")),
        });
        let fraud = match opt("NEO4J_URL") {
            Some(url) => Some(FraudConfig {
                url,
                user: var("NEO4J_USER")?,
                password: var("NEO4J_PASSWORD")?,
                key: var("FRAUD_KEY")?,
            }),
            None => None,
        };
        let clickhouse = match opt("CLICKHOUSE_URL") {
            Some(url) => Some(ClickhouseConfig {
                url,
                user: var("CLICKHOUSE_USER")?,
                password: var("CLICKHOUSE_PASSWORD")?,
                database: var("CLICKHOUSE_DB")?,
            }),
            None => None,
        };
        Ok(Config {
            database_url: var("DATABASE_URL")?,
            redis_url: var("REDIS_URL")?,
            nats_url: var("NATS_URL")?,
            bind_addr,
            cookie_secure,
            catalog,
            money,
            questdb_url: opt("QUESTDB_URL"),
            clickhouse,
            meaning: opt("QDRANT_URL").zip(opt("MODEL_DIR").map(PathBuf::from)),
            fraud,
            cassandra_addr: opt("CASSANDRA_ADDR"),
            telegram: opt("TELEGRAM_BOT_TOKEN").map(|token| {
                let base = opt("TELEGRAM_API_BASE");
                (
                    base.unwrap_or_else(|| "https://api.telegram.org".to_owned()),
                    token,
                )
            }),
            risingwave: opt("RISINGWAVE_URL").zip(opt("RISINGWAVE_NATS")),
            web_dist: std::env::var("WEB_DIST").ok().map(PathBuf::from),
        })
    }
}
