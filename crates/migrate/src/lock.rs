use anyhow::ensure;
use sqlx::MySqlConnection;

// Lock names are server-wide and at most 64 characters.
pub async fn acquire(conn: &mut MySqlConnection, wait_seconds: i64) -> anyhow::Result<()> {
    let acquired: Option<i64> =
        sqlx::query_scalar("SELECT GET_LOCK(CONCAT('pgb_migrate:', MD5(DATABASE())), ?)")
            .bind(wait_seconds)
            .fetch_one(conn)
            .await?;
    ensure!(
        acquired == Some(1),
        "another process is still migrating this database"
    );
    Ok(())
}
