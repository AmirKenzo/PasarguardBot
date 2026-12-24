// Skipped without `TEST_DATABASE_URL` and `TEST_REDIS_URL`.

mod fixes;
mod live_panels;
mod logs;
mod money;
mod panel;
mod reseller;

use std::future::Future;
use std::str::FromStr;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicI64, Ordering};

use pgb_core::config::Config;
use pgb_core::time::now_secs;
use pgb_core::{AppContext, Db};
use pgb_domain::models::Service;
use pgb_domain::repo::{panels, secrets, services, settings, user as user_repo};
use pgb_telegram::TelegramClient;
use serde_json::{Value, json};
use sqlx::mysql::MySqlConnectOptions;
use sqlx::{ConnectOptions, Connection, Executor, MySqlConnection};
use tokio::runtime::Runtime;
use tokio::sync::{Mutex, OnceCell};

use crate::Ctx;
pub(crate) use panel::{Fault, MockPanel};

const HEAD_SCHEMA: &str = include_str!("../../../migrate/tests/head_schema.sql");
const DATABASE: &str = "pgb_services_test";

const TRIGGERS: [&str; 3] = [
    "CREATE TRIGGER bad_service_insert BEFORE INSERT ON services FOR EACH ROW \
     IF NEW.username LIKE 'badinsert%' THEN SIGNAL SQLSTATE '45000'; END IF",
    "CREATE TRIGGER bad_service_update BEFORE UPDATE ON services FOR EACH ROW \
     IF NEW.username LIKE 'badupdate%' THEN SIGNAL SQLSTATE '45000'; END IF",
    "CREATE TRIGGER bad_account_insert BEFORE INSERT ON reseller_accounts FOR EACH ROW \
     IF NEW.username LIKE 'badinsert%' THEN SIGNAL SQLSTATE '45000'; END IF",
];

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().unwrap());
static WORLD: OnceCell<World> = OnceCell::const_new();
static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());
static NEXT_ID: AtomicI64 = AtomicI64::new(1_000_000);

pub(crate) struct World {
    pub ctx: Ctx,
    pub panel: MockPanel,
    _root: tempfile::TempDir,
}

pub(crate) fn run<Fut: Future<Output = ()>>(test: impl FnOnce(&'static World) -> Fut) {
    let vars = ["TEST_DATABASE_URL", "TEST_REDIS_URL"].map(std::env::var);
    let [Ok(database), Ok(redis)] = vars else {
        eprintln!("skipped: TEST_DATABASE_URL and TEST_REDIS_URL are not set");
        return;
    };
    RUNTIME.block_on(async {
        let _turn = ONE_AT_A_TIME.lock().await;
        let world = WORLD.get_or_init(|| World::start(&database, &redis)).await;
        world.panel.reset();
        world.set(default_settings()).await;
        test(world).await;
    });
}

fn default_settings() -> Value {
    json!({
        "sale_mode": true,
        "reseller_sale_mode": true,
        "manual_auto_confirm": true,
        "manual_bonus_enabled": false,
        "crypto_bonus_enabled": false,
    })
}

impl World {
    async fn start(database: &str, redis: &str) -> Self {
        let server = MySqlConnectOptions::from_str(database).unwrap();
        let mut conn = MySqlConnection::connect_with(&server).await.unwrap();
        conn.execute(format!("DROP DATABASE IF EXISTS {DATABASE}").as_str())
            .await
            .unwrap();
        let create = format!("CREATE DATABASE {DATABASE} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci");
        conn.execute(create.as_str()).await.unwrap();
        let options = server.database(DATABASE);
        let mut conn = MySqlConnection::connect_with(&options).await.unwrap();
        let schema = HEAD_SCHEMA.replace("\r\n", "\n");
        for statement in schema.split(";\n").filter(|part| !part.trim().is_empty()) {
            conn.execute(statement).await.unwrap();
        }
        for trigger in TRIGGERS {
            conn.execute(trigger).await.unwrap();
        }
        conn.execute("INSERT INTO settings (id) VALUES (1)")
            .await
            .unwrap();
        conn.execute(
            "INSERT INTO referral_settings (id, referral_reward_amount, referral_bonus_amount) \
             VALUES (1, 500, 300)",
        )
        .await
        .unwrap();

        let root = tempfile::tempdir().unwrap();
        let env = [
            ("BOT_TOKEN", "1:test"),
            ("API_ID", "1"),
            ("API_HASH", "test"),
            ("ADMIN_ID", "1"),
            ("SQLALCHEMY_DATABASE_URL", options.to_url_lossy().as_str()),
            ("REDIS_URL", redis),
            ("SEND_QUEUE_ENABLED", "true"),
            (
                "REDIS_NAMESPACE_PREFIX",
                &format!("test:{:016x}", rand::random::<u64>()),
            ),
        ]
        .map(|(key, value)| (key.to_string(), value.to_string()));
        let config = Config::load_from(root.path(), env).unwrap();
        let app = AppContext::init(config).await.unwrap();
        secrets::ensure_secrets(&app.db).await.unwrap();
        let tg = TelegramClient::offline(&root.path().join("test.session")).unwrap();
        let ctx = Ctx::new(app, tg);

        let panel = MockPanel::start().await;
        let sql = format!(
            "INSERT INTO panels (code, name, enable, base_url, username, password, cookie, button_settings, \
             subscription_settings, test_settings, renewal_settings, feature_settings, auth_type) \
             VALUES (1, 'main', 1, '{}', '-', '', 'pg_key_test', '{{}}', '{{}}', '{{}}', '{{}}', '{{}}', 'api_key')",
            panel.url
        );
        sqlx::query(&sql).execute(ctx.app.db.pool()).await.unwrap();
        panels::get_panel_by_code(&ctx.app.db, 1).await.unwrap().unwrap();
        Self {
            ctx,
            panel,
            _root: root,
        }
    }

    pub fn db(&self) -> &Db {
        &self.ctx.app.db
    }

    pub fn id(&self) -> i64 {
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn sql(&self, sql: &str) -> u64 {
        sqlx::query(sql)
            .execute(self.db().pool())
            .await
            .unwrap()
            .rows_affected()
    }

    pub async fn set(&self, values: Value) {
        let updates: Vec<(&str, Value)> = values
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.as_str(), value.clone()))
            .collect();
        settings::update_setting(self.db(), 1, &updates).await.unwrap();
    }

    pub async fn user(&self, amount: i64) -> i64 {
        let id = self.id();
        self.sql(&format!("INSERT INTO user (id, amount) VALUES ({id}, {amount})"))
            .await;
        id
    }

    pub async fn plan(&self, price: i64, storage: i64, duration: i64) -> i64 {
        let id = self.id();
        self.sql(&format!(
            "INSERT INTO plans (id, price, storage, duration, panel_code, plan_type, \
             data_limit_reset_strategy, ip_limit) VALUES ({id}, {price}, {storage}, {duration}, 1, \
             'volume', 'no_reset', 0)"
        ))
        .await;
        id
    }

    pub async fn discount(&self, percent: i64, usage_limit: i64) -> String {
        let code = format!("CODE{}", self.id());
        self.sql(&format!(
            "INSERT INTO discount_codes (code, discount_percentage, is_public, usage_limit, times_used, \
             created_at) VALUES ('{code}', {percent}, 1, {usage_limit}, 0, {})",
            now_secs()
        ))
        .await;
        code
    }

    pub async fn discount_uses(&self, code: &str) -> i64 {
        let sql = format!("SELECT CAST(times_used AS SIGNED) FROM discount_codes WHERE code = '{code}'");
        sqlx::query_scalar(&sql)
            .fetch_one(self.db().pool())
            .await
            .unwrap()
    }

    pub async fn balance(&self, user_id: i64) -> i64 {
        user_repo::read_user(self.db(), user_id)
            .await
            .unwrap()
            .unwrap()
            .amount
            .unwrap()
    }

    pub async fn ledger(&self, user_id: i64) -> Vec<(i64, String)> {
        let sql = format!("SELECT delta, reason FROM wallet_ledger WHERE user_id = {user_id} ORDER BY id");
        sqlx::query_as(&sql).fetch_all(self.db().pool()).await.unwrap()
    }

    pub async fn services(&self, user_id: i64) -> Vec<Service> {
        services::get_services_reverse(self.db(), user_id).await
    }
}

pub(crate) fn entry(delta: i64, reason: &str) -> (i64, String) {
    (delta, reason.to_string())
}
