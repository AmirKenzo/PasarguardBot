use std::borrow::Cow;
use std::time::Duration;

use anyhow::Context;
use sqlx::any::{AnyPoolOptions, install_default_drivers};
use sqlx::mysql::MySqlPoolOptions;
use sqlx::{AnyPool, MySqlPool};

use crate::config::Config;

/// SQLAlchemy lets a pool grow without a limit; the server's own limit applies before this one.
const UNLIMITED_CONNECTIONS: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    MySql,
}

impl Dialect {
    pub fn name(self) -> &'static str {
        match self {
            Dialect::MySql => "mysql",
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum DbUrlError {
    #[error("SQLALCHEMY_DATABASE_URL is not a database URL")]
    Malformed,
    #[error("unsupported database {0:?} in SQLALCHEMY_DATABASE_URL: PasarguardBot needs MySQL or MariaDB")]
    UnsupportedScheme(String),
}

/// SQLAlchemy accepts characters in the user name and password that a strict URL parser does not.
pub fn sqlx_url(sqlalchemy_url: &str) -> Result<String, DbUrlError> {
    let (scheme, rest) = sqlalchemy_url
        .trim()
        .split_once("://")
        .ok_or(DbUrlError::Malformed)?;
    let database = scheme.split('+').next().unwrap_or(scheme).to_ascii_lowercase();
    if !matches!(database.as_str(), "mysql" | "mariadb") {
        return Err(DbUrlError::UnsupportedScheme(database));
    }
    let (login, address) = match rest.split_once('@') {
        Some((login, address)) => {
            let (user, password) = login.split_once(':').unwrap_or((login, ""));
            (format!("{}:{}@", escape(user), escape(password)), address)
        }
        None => (String::new(), rest),
    };
    let address = address
        .replace("?unix_socket=", "?socket=")
        .replace("&unix_socket=", "&socket=");
    Ok(format!("mysql://{login}{address}"))
}

fn escape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    for (index, byte) in bytes.iter().enumerate() {
        let is_escape = *byte == b'%'
            && bytes
                .get(index + 1..index + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit));
        if is_escape || byte.is_ascii_alphanumeric() || b"-._~".contains(byte) {
            out.push(char::from(*byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn max_connections(config: &Config) -> u32 {
    let (size, overflow) = (config.sqlalchemy_pool_size, config.sqlalchemy_max_overflow);
    if size <= 0 || overflow < 0 {
        return UNLIMITED_CONNECTIONS;
    }
    u32::try_from(size.saturating_add(overflow))
        .map_or(UNLIMITED_CONNECTIONS, |max| max.min(UNLIMITED_CONNECTIONS))
}

pub async fn connect_mysql(config: &Config) -> anyhow::Result<MySqlPool> {
    MySqlPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(config.sqlalchemy_pool_timeout.max(1)))
        .connect(&sqlx_url(config.database_url.expose())?)
        .await
        .context("cannot connect to the database")
}

const PING_AFTER_IDLE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct Db {
    pool: AnyPool,
    dialect: Dialect,
}

impl Db {
    pub async fn connect(config: &Config) -> anyhow::Result<Self> {
        install_default_drivers();
        let url = sqlx_url(config.database_url.expose())?;
        let pool = AnyPoolOptions::new()
            .max_connections(max_connections(config))
            .min_connections(0)
            .acquire_timeout(Duration::from_secs(config.sqlalchemy_pool_timeout.max(1)))
            .max_lifetime(Duration::from_secs(300))
            .idle_timeout(Duration::from_secs(120))
            .test_before_acquire(false)
            .before_acquire(|conn, meta| {
                Box::pin(async move {
                    if meta.idle_for >= PING_AFTER_IDLE {
                        sqlx::Connection::ping(conn).await?;
                    }
                    Ok(true)
                })
            })
            .connect(&url)
            .await
            .context("cannot connect to the database")?;
        Ok(Self {
            pool,
            dialect: Dialect::MySql,
        })
    }

    pub fn from_pool(pool: AnyPool, dialect: Dialect) -> Self {
        Self { pool, dialect }
    }

    pub fn pool(&self) -> &AnyPool {
        &self.pool
    }

    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    pub fn sql<'a>(&self, query: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(query)
    }

    pub async fn ping(&self) -> bool {
        sqlx::query("SELECT 1").execute(&self.pool).await.is_ok()
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use sqlx::mysql::MySqlConnectOptions;

    use super::*;

    #[test]
    fn reads_sqlalchemy_urls() {
        assert_eq!(
            sqlx_url("mysql+asyncmy://bot:p%40ss@mariadb:3306/bot?charset=utf8mb4").unwrap(),
            "mysql://bot:p%40ss@mariadb:3306/bot?charset=utf8mb4"
        );
        assert_eq!(
            sqlx_url("mariadb+asyncmy://bot:a/b#c?%d:e@h/bot").unwrap(),
            "mysql://bot:a%2Fb%23c%3F%25d%3Ae@h/bot"
        );
        assert_eq!(sqlx_url("mysql://h/bot").unwrap(), "mysql://h/bot");
        for url in [
            "mysql://bot:a/b#c?%d:e@h/bot",
            "mysql://bot@h/bot",
            "mysql://h:1/bot?x=1",
        ] {
            MySqlConnectOptions::from_str(&sqlx_url(url).unwrap()).unwrap();
        }
    }

    #[test]
    fn refuses_other_databases() {
        for (url, name) in [
            ("sqlite+aiosqlite:///./bot.db", "sqlite"),
            ("postgresql+asyncpg://u:p@h/d", "postgresql"),
        ] {
            let err = sqlx_url(url).unwrap_err();
            assert_eq!(err, DbUrlError::UnsupportedScheme(name.into()));
            assert!(err.to_string().contains("needs MySQL or MariaDB"));
        }
        assert_eq!(sqlx_url("bot.db"), Err(DbUrlError::Malformed));
    }
}
