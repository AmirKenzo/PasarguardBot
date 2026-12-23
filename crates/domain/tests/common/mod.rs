use std::str::FromStr;

use pgb_core::{Db, Dialect};
use sqlx::any::{AnyPoolOptions, install_default_drivers};
use sqlx::mysql::MySqlConnectOptions;
use sqlx::{ConnectOptions, Connection, Executor, MySqlConnection};

const HEAD_SCHEMA: &str = include_str!("../../../migrate/tests/head_schema.sql");

pub struct TestDb {
    server: MySqlConnectOptions,
    name: String,
    pub db: Db,
}

impl TestDb {
    pub async fn create() -> Option<Self> {
        let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
            eprintln!("skipped: TEST_DATABASE_URL is not set");
            return None;
        };
        install_default_drivers();
        let server = MySqlConnectOptions::from_str(&url).unwrap();
        let name = format!("pgb_domain_{:016x}", rand::random::<u64>());
        let create = format!("CREATE DATABASE {name} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci");
        let mut conn = MySqlConnection::connect_with(&server).await.unwrap();
        conn.execute(create.as_str()).await.unwrap();
        let options = server.clone().database(&name);
        let mut conn = MySqlConnection::connect_with(&options).await.unwrap();
        let schema = HEAD_SCHEMA.replace("\r\n", "\n");
        for statement in schema.split(";\n").filter(|part| !part.trim().is_empty()) {
            conn.execute(statement).await.unwrap();
        }
        let pool = AnyPoolOptions::new()
            .max_connections(8)
            .connect(options.to_url_lossy().as_str())
            .await
            .unwrap();
        let db = Db::from_pool(pool, Dialect::MySql);
        Some(Self { server, name, db })
    }

    pub async fn drop(self) {
        self.db.close().await;
        let mut conn = MySqlConnection::connect_with(&self.server).await.unwrap();
        let drop = format!("DROP DATABASE {}", self.name);
        conn.execute(drop.as_str()).await.unwrap();
    }
}
