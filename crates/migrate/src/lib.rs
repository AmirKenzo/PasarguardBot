mod chain;
mod legacy_secrets;
mod lock;
mod revision;
mod schema;
mod statement;
mod steps;
#[cfg(test)]
mod tests;
mod version;

use anyhow::Context;
use sqlx::{Connection, MySqlConnection, MySqlPool};

use chain::CHAIN;
pub use legacy_secrets::LegacySecrets;
use revision::Revision;

const LOCK_WAIT_SECONDS: i64 = 600;

pub async fn upgrade(db: &MySqlPool, secrets: &LegacySecrets) -> anyhow::Result<Vec<String>> {
    // A pooled connection would keep the lock after a failure.
    let mut conn = db.acquire().await?.detach();
    let applied = upgrade_locked(&mut conn, secrets).await;
    if let Err(err) = conn.close().await {
        tracing::debug!("closing the migration connection failed: {err}");
    }
    applied
}

async fn upgrade_locked(conn: &mut MySqlConnection, secrets: &LegacySecrets) -> anyhow::Result<Vec<String>> {
    lock::acquire(conn, LOCK_WAIT_SECONDS).await?;
    run(conn, CHAIN, secrets).await
}

async fn run(
    conn: &mut MySqlConnection,
    chain: &[Revision],
    secrets: &LegacySecrets,
) -> anyhow::Result<Vec<String>> {
    let done = version::applied_count(conn, chain).await?;
    if done == 0 {
        version::create_table(conn).await?;
    }
    let mut previous = done.checked_sub(1).map(|index| chain[index].id);
    let mut applied = Vec::new();
    for revision in &chain[done..] {
        tracing::info!("applying database revision {}", revision.id);
        revision
            .apply(conn, secrets)
            .await
            .with_context(|| format!("database revision {} failed", revision.id))?;
        version::advance(conn, previous, revision.id).await?;
        previous = Some(revision.id);
        applied.push(revision.id.to_owned());
    }
    Ok(applied)
}
