/// Settings read from the environment (or `.env`) at startup.
#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub redis_url: String,
    pub nats_url: String,
    pub bind_addr: String,
    pub cookie_secure: bool,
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
        Ok(Config {
            database_url: var("DATABASE_URL")?,
            redis_url: var("REDIS_URL")?,
            nats_url: var("NATS_URL")?,
            bind_addr: var("BIND_ADDR")?,
            cookie_secure,
        })
    }
}
