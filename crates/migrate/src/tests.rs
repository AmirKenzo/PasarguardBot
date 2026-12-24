use std::str::FromStr;
use std::time::Duration;

use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
use sqlx::{Connection, Executor, MySqlConnection, MySqlPool, Row};

use crate::chain::CHAIN;
use crate::revision::Revision;
use crate::statement::parse_file;
use crate::{LegacySecrets, lock, run, upgrade, version};

const HEAD: &str = "b7e2d9c4a1f8";
const HEAD_SCHEMA: &str = include_str!("../tests/head_schema.sql");
const OLD_ROWS: &str = include_str!("../tests/old_rows.sql");

struct TestDb {
    name: String,
    pool: MySqlPool,
}

impl TestDb {
    async fn create() -> Option<Self> {
        let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
            eprintln!("skipped: TEST_DATABASE_URL is not set");
            return None;
        };
        let server = MySqlConnectOptions::from_str(&url).unwrap();
        let name = format!("pgb_migrate_{:016x}", rand::random::<u64>());
        let create = format!("CREATE DATABASE {name} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci");
        let mut conn = MySqlConnection::connect_with(&server).await.unwrap();
        conn.execute(create.as_str()).await.unwrap();
        let pool = MySqlPoolOptions::new()
            .connect_with(server.database(&name))
            .await
            .unwrap();
        Some(Self { name, pool })
    }

    async fn at_head() -> Self {
        let db = Self::create().await.unwrap();
        db.script(HEAD_SCHEMA).await;
        db
    }

    async fn with_old_rows() -> Option<Self> {
        let db = Self::create().await?;
        db.upgrade_to("b96b89b8f07d").await;
        db.script(OLD_ROWS).await;
        Some(db)
    }

    async fn conn(&self) -> MySqlConnection {
        self.pool.acquire().await.unwrap().detach()
    }

    async fn upgrade(&self) -> anyhow::Result<Vec<String>> {
        upgrade(&self.pool, &LegacySecrets::default()).await
    }

    async fn upgrade_to(&self, revision: &str) {
        let end = CHAIN.iter().position(|r| r.id == revision).unwrap() + 1;
        run(&mut self.conn().await, &CHAIN[..end], &LegacySecrets::default())
            .await
            .unwrap();
    }

    async fn script(&self, sql: &str) {
        let sql = sql.replace("\r\n", "\n");
        for statement in sql.split(";\n").filter(|part| !part.trim().is_empty()) {
            self.pool.execute(statement).await.unwrap();
        }
    }

    async fn text(&self, sql: &str) -> String {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    async fn settings(&self, section: &str) -> serde_json::Value {
        let query = format!("SELECT CAST({section} AS CHAR) FROM settings WHERE id = 2");
        serde_json::from_str(&self.text(&query).await).unwrap()
    }

    async fn tables(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT CAST(table_name AS CHAR) FROM information_schema.tables
             WHERE table_schema = DATABASE() ORDER BY table_name",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn schema(&self) -> Vec<String> {
        let mut schema = Vec::new();
        for table in self.tables().await {
            let query = format!("SHOW CREATE TABLE `{table}`");
            let definition: String = self.pool.fetch_one(query.as_str()).await.unwrap().get(1);
            let words: Vec<_> = definition
                .split(' ')
                .filter(|word| !word.starts_with("AUTO_INCREMENT="))
                .collect();
            schema.push(words.join(" "));
        }
        schema
    }

    async fn checksums(&self) -> Vec<(String, Option<i64>)> {
        let mut checksums = Vec::new();
        for table in self.tables().await {
            if table != "secrets" {
                let query = format!("CHECKSUM TABLE `{table}`");
                let row = self.pool.fetch_one(query.as_str()).await.unwrap();
                checksums.push((table, row.get(1)));
            }
        }
        checksums
    }

    async fn drop(self) {
        let query = format!("DROP DATABASE {}", self.name);
        self.pool.execute(query.as_str()).await.unwrap();
    }
}

async fn run_first_statements(conn: &mut MySqlConnection, revision: &Revision, count: usize) -> bool {
    let mut left = count;
    for step in revision.steps {
        let Some(sql) = step.sql() else {
            if left == 0 {
                return false;
            }
            left -= 1;
            step.run(conn, &LegacySecrets::default()).await.unwrap();
            continue;
        };
        for statement in parse_file(sql) {
            if left == 0 {
                return false;
            }
            left -= 1;
            statement.unwrap().run(conn).await.unwrap();
        }
    }
    true
}

#[tokio::test]
async fn an_empty_database_gets_the_alembic_schema() {
    let Some(db) = TestDb::create().await else { return };
    assert_eq!(db.upgrade().await.unwrap().len(), CHAIN.len());
    assert_eq!(db.text("SELECT version_num FROM alembic_version").await, HEAD);
    assert!(db.upgrade().await.unwrap().is_empty());

    let expected = TestDb::at_head().await;
    assert_eq!(db.schema().await, expected.schema().await);
    expected.drop().await;
    db.drop().await;
}

#[tokio::test]
async fn a_database_at_head_is_left_alone() {
    let Some(db) = TestDb::with_old_rows().await else {
        return;
    };
    db.upgrade().await.unwrap();
    let before = (db.schema().await, db.checksums().await);
    let secrets = db
        .text("SELECT GROUP_CONCAT(value ORDER BY id) FROM secrets")
        .await;
    assert!(db.upgrade().await.unwrap().is_empty());
    assert_eq!((db.schema().await, db.checksums().await), before);
    assert_eq!(
        db.text("SELECT GROUP_CONCAT(value ORDER BY id) FROM secrets")
            .await,
        secrets
    );
    db.drop().await;
}

#[tokio::test]
async fn old_rows_are_converted() {
    let Some(db) = TestDb::with_old_rows().await else {
        return;
    };
    db.upgrade_to("e7a9c3d5b1f2").await;
    db.script(
        "INSERT INTO referral_rewards (id, referrer_id, referred_id, reward_amount, bonus_amount, created_at)
         VALUES (1, 5, 6, 10, 0, 1), (2, 5, 6, 20, 0, 2), (3, 5, 7, 30, 0, 3);
         UPDATE settings SET core_settings = JSON_SET(core_settings, '$.glass_buttons_mode', TRUE);\n",
    )
    .await;
    db.upgrade().await.unwrap();

    let core = db.settings("core_settings").await;
    assert_eq!(core["bot_mode"], false);
    assert_eq!(core["backup_interval_hours"], 6);
    assert_eq!(core.get("glass_buttons_mode"), None);
    let payment = db.settings("payment_settings").await;
    assert_eq!(payment["manual_card_visibility"], "all");
    assert_eq!(payment["arz_usd"], serde_json::Value::Null);
    assert_eq!(payment["manual_deposit_max"], 9_000_000_000_i64);
    assert_eq!(payment["pay_phone_verify"], true);

    let results = [
        (
            "SELECT GROUP_CONCAT(type ORDER BY id) FROM wallets",
            "USDT-TRC20,USDT-TRC20,USDT-TON,USDT-BEP20,TRX",
        ),
        (
            "SELECT GROUP_CONCAT(IFNULL(arz, 'none') ORDER BY order_id) FROM cryptopayments",
            "USDT-TRC20,USDT-TRC20,USDT-TON,none",
        ),
        ("SELECT GROUP_CONCAT(id ORDER BY id) FROM referral_rewards", "1,3"),
        (
            "SELECT GROUP_CONCAT(button_text ORDER BY id SEPARATOR '|') FROM keyboard_buttons",
            "Buy|「Glass」|Plain|「Other」",
        ),
        (
            "SELECT GROUP_CONCAT(IFNULL(billed_traffic, 'none') ORDER BY code) FROM reseller_accounts",
            "900,77,none,none,none",
        ),
        (
            "SELECT GROUP_CONCAT(IFNULL(extra_users, 'none') ORDER BY code) FROM reseller_accounts",
            "5,none,none,none,none",
        ),
        (
            "SELECT GROUP_CONCAT(addon_user_price ORDER BY id) FROM reseller_plans",
            "3500,2000,0",
        ),
        (
            "SELECT GROUP_CONCAT(CONCAT(`key`, ':', lang) ORDER BY id) FROM bot_texts",
            "a:fa,b:fa,c:en",
        ),
    ];
    for (query, expected) in results {
        assert_eq!(db.text(query).await, expected, "{query}");
    }
    db.script("INSERT INTO bot_texts (`key`, value, lang) VALUES ('a', 'x', 'en');\n")
        .await;
    db.drop().await;
}

#[tokio::test]
async fn every_interruption_point_can_be_continued() {
    let Some(clean) = TestDb::with_old_rows().await else {
        return;
    };
    clean.upgrade().await.unwrap();

    let db = TestDb::with_old_rows().await.unwrap();
    let mut conn = db.conn().await;
    let done = version::applied_count(&mut conn, CHAIN).await.unwrap();
    for pair in CHAIN[done - 1..].windows(2) {
        let mut count = 0;
        while !run_first_statements(&mut conn, &pair[1], count).await {
            count += 1;
        }
        version::advance(&mut conn, Some(pair[0].id), pair[1].id)
            .await
            .unwrap();
    }
    assert_eq!(db.schema().await, clean.schema().await);
    assert_eq!(db.checksums().await, clean.checksums().await);
    db.drop().await;
    clean.drop().await;
}

#[tokio::test]
async fn cancelled_runs_are_finished_by_the_next_one() {
    let Some(db) = TestDb::create().await else { return };
    let mut cancelled = 0;
    while let Err(_elapsed) = tokio::time::timeout(Duration::from_millis(200 * (cancelled + 1)), db.upgrade())
        .await
        .map(Result::unwrap)
    {
        cancelled += 1;
    }
    assert!(cancelled > 0);

    let expected = TestDb::at_head().await;
    assert_eq!(db.schema().await, expected.schema().await);
    expected.drop().await;
    db.drop().await;
}

#[tokio::test]
async fn two_processes_do_not_migrate_together() {
    let Some(db) = TestDb::create().await else { return };
    let mut holder = db.conn().await;
    lock::acquire(&mut holder, 0).await.unwrap();
    assert!(lock::acquire(&mut db.conn().await, 0).await.is_err());
    holder.close().await.unwrap();

    let (first, second) = tokio::join!(db.upgrade(), db.upgrade());
    let mut applied = [first.unwrap().len(), second.unwrap().len()];
    applied.sort_unstable();
    assert_eq!(applied, [0, CHAIN.len()]);
    db.drop().await;
}

#[tokio::test]
async fn unclear_versions_are_refused_without_changes() {
    let Some(db) = TestDb::create().await else { return };
    db.upgrade_to("c0318902a99a").await;
    let before = db.schema().await;
    let refused = [
        (
            "UPDATE alembic_version SET version_num = 'ffffffffffff';\n",
            "does not know",
        ),
        (
            "INSERT INTO alembic_version VALUES ('c0318902a99a');\n",
            "one row but has 2",
        ),
    ];
    for (change, message) in refused {
        db.script(change).await;
        let error = db.upgrade().await.unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
        assert_eq!(db.schema().await, before);
    }
    db.drop().await;
}

#[tokio::test]
async fn a_lost_version_is_refused_but_a_half_created_database_is_finished() {
    let Some(db) = TestDb::create().await else { return };
    run_first_statements(&mut db.conn().await, &CHAIN[0], 5).await;
    assert_eq!(db.upgrade().await.unwrap().len(), CHAIN.len());
    db.script("DELETE FROM alembic_version;\n").await;
    let error = db.upgrade().await.unwrap_err().to_string();
    assert!(error.contains("has no revision"), "{error}");
    db.drop().await;
}

#[tokio::test]
async fn a_half_renamed_audit_log_is_repaired() {
    let Some(db) = TestDb::create().await else { return };
    db.upgrade_to("a4d7e2c1b908").await;
    db.script(
        "RENAME TABLE panel_audit_logs TO audit_logs;
         INSERT INTO audit_logs (admin_id, action, created_at) VALUES (5, 'login', 1);
         UPDATE alembic_version SET version_num = 'c9fe357f1c0d';\n",
    )
    .await;
    db.upgrade_to("d6a3f9c1e7b5").await;
    db.upgrade().await.unwrap();
    assert_eq!(
        db.text("SELECT CAST(actor_id AS CHAR) FROM audit_logs").await,
        "5"
    );

    let expected = TestDb::at_head().await;
    assert_eq!(db.schema().await, expected.schema().await);
    expected.drop().await;
    db.drop().await;
}
