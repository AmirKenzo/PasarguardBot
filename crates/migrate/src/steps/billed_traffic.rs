use sqlx::{Connection, MySqlConnection};

use super::loose_json;

pub async fn run(conn: &mut MySqlConnection) -> anyhow::Result<()> {
    let mut tx = conn.begin().await?;
    let accounts: Vec<(i64, String)> = sqlx::query_as(
        "SELECT code, billing_state FROM reseller_accounts
         WHERE pricing_mode = 'usage' AND billed_traffic IS NULL AND billing_state IS NOT NULL",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (code, state) in accounts {
        let Some(counter) = last_used_traffic(&state) else {
            continue;
        };
        sqlx::query("UPDATE reseller_accounts SET billed_traffic = ? WHERE code = ?")
            .bind(counter)
            .bind(code)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

fn last_used_traffic(state: &str) -> Option<i64> {
    loose_json::to_int(loose_json::object(state)?.get("last_used_traffic")?)
}
