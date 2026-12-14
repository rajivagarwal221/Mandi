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
        Ok(Config {
            database_url: var("DATABASE_URL")?,
            redis_url: var("REDIS_URL")?,
            nats_url: var("NATS_URL")?,
            bind_addr: var("BIND_ADDR")?,
            cookie_secure,
            catalog,
            web_dist: std::env::var("WEB_DIST").ok().map(PathBuf::from),
        })
    }
}
