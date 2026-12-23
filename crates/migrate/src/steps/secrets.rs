use sqlx::{Connection, MySqlConnection};

use crate::legacy_secrets::LegacySecrets;

pub async fn run(conn: &mut MySqlConnection, legacy: &LegacySecrets) -> anyhow::Result<()> {
    let secrets = [
        ("crypto_key", &legacy.crypto_key),
        ("webhook_secret", &legacy.webhook_secret),
    ];
    let mut tx = conn.begin().await?;
    for (name, value) in secrets {
        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM secrets WHERE name = ?")
            .bind(name)
            .fetch_one(&mut *tx)
            .await?;
        if exists > 0 {
            continue;
        }
        let value = value
            .clone()
            .unwrap_or_else(|| hex::encode(rand::random::<[u8; 32]>()));
        sqlx::query("INSERT INTO secrets (name, value) VALUES (?, ?)")
            .bind(name)
            .bind(value)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
