use std::sync::Arc;
use std::time::{Duration, Instant};

use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::config::Config;

pub fn namespace(prefix: &str, bot_token: &str) -> String {
    let prefix = prefix.trim();
    if !prefix.is_empty() {
        return prefix.trim_end_matches(':').to_string();
    }
    let digest = Sha256::digest(bot_token.as_bytes());
    format!("bot:{}", &hex::encode(digest)[..16])
}

#[derive(Clone)]
pub struct RedisClient {
    inner: Arc<Inner>,
}

struct Inner {
    url: String,
    namespace: String,
    retry_after: Duration,
    connect_timeout: Duration,
    response_timeout: Option<Duration>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    manager: Option<ConnectionManager>,
    last_failure: Option<Instant>,
}

impl RedisClient {
    pub fn new(config: &Config) -> Self {
        Self {
            inner: Arc::new(Inner {
                url: config.redis_url.expose().to_string(),
                namespace: namespace(&config.redis_namespace_prefix, config.bot_token.expose()),
                retry_after: Duration::from_secs_f64(config.redis_retry_interval_seconds.max(0.0)),
                connect_timeout: Duration::from_secs_f64(config.redis_socket_connect_timeout.max(0.1)),
                response_timeout: (config.redis_socket_timeout > 0.0)
                    .then(|| Duration::from_secs_f64(config.redis_socket_timeout)),
                state: Mutex::new(State::default()),
            }),
        }
    }

    pub fn namespace(&self) -> &str {
        &self.inner.namespace
    }

    pub fn key(&self, suffix: &str) -> String {
        format!("{}:{suffix}", self.inner.namespace)
    }

    pub async fn get(&self) -> Option<ConnectionManager> {
        let mut state = self.inner.state.lock().await;
        if let Some(manager) = &state.manager {
            return Some(manager.clone());
        }
        if let Some(failed_at) = state.last_failure
            && failed_at.elapsed() < self.inner.retry_after
        {
            return None;
        }
        match self.connect().await {
            Ok(manager) => {
                state.manager = Some(manager.clone());
                state.last_failure = None;
                Some(manager)
            }
            Err(err) => {
                state.last_failure = Some(Instant::now());
                tracing::warn!("Redis unavailable: {err}");
                None
            }
        }
    }

    async fn connect(&self) -> redis::RedisResult<ConnectionManager> {
        let client = redis::Client::open(self.inner.url.as_str())?;
        let mut config = ConnectionManagerConfig::new().set_connection_timeout(self.inner.connect_timeout);
        if let Some(timeout) = self.inner.response_timeout {
            config = config.set_response_timeout(timeout);
        }
        let mut manager = tokio::time::timeout(
            self.inner.connect_timeout * 2,
            client.get_connection_manager_with_config(config),
        )
        .await
        .map_err(|_| redis::RedisError::from((redis::ErrorKind::IoError, "connect timeout")))??;
        redis::cmd("PING").query_async::<String>(&mut manager).await?;
        Ok(manager)
    }

    pub async fn ping(&self) -> bool {
        match self.get().await {
            Some(mut conn) => redis::cmd("PING").query_async::<String>(&mut conn).await.is_ok(),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespaces_are_the_python_ones() {
        assert_eq!(namespace(" shop:: ", "77:token"), "shop");
        assert_eq!(
            namespace("pasarguardbot:mainbot", "77:token"),
            "pasarguardbot:mainbot"
        );
        assert_eq!(namespace(" ", "77:token"), "bot:05958d3783e14cb7");
    }
}
