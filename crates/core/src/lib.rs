pub mod config;
pub mod db;
mod dotenv;
pub mod encoding;
pub mod i18n;
pub mod logfile;
pub mod panel_type;
pub mod redis;
pub mod send_queue;
pub mod telemetry;
pub mod time;

use std::sync::Arc;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const HTTP_USER_AGENT: &str = concat!("PasarguardBot/", env!("CARGO_PKG_VERSION"));

pub use config::{Config, Secret};
pub use db::{Db, Dialect};
pub use i18n::I18n;
pub use redis::RedisClient;
pub use send_queue::SendQueue;

#[derive(Clone)]
pub struct AppContext {
    pub config: Arc<Config>,
    pub db: Db,
    pub redis: RedisClient,
    pub send_queue: SendQueue,
    pub i18n: Arc<I18n>,
}

impl AppContext {
    pub async fn init(config: Config) -> anyhow::Result<Self> {
        time::set_zone(config.timezone);
        let db = Db::connect(&config).await?;
        let redis = RedisClient::new(&config);
        let send_queue = SendQueue::new(&config, redis.clone());
        let i18n = I18n::shared();
        Ok(Self {
            config: Arc::new(config),
            db,
            redis,
            send_queue,
            i18n,
        })
    }
}
