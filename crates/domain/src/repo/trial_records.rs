use pgb_core::Db;
use sqlx::AnyConnection;

use crate::db::{self, DbResult, SqlValue, fetch_model};
use crate::models::TrialRecord;

pub async fn insert(db: &Db, tx: &mut AnyConnection, values: Vec<(&str, SqlValue)>) -> DbResult<()> {
    db::insert::<TrialRecord>(db, tx, values).await?;
    Ok(())
}

pub async fn set_ended(
    db: &Db,
    service_code: i64,
    ended_at: i64,
    ended_by: &str,
    used_bytes: Option<i64>,
) -> DbResult<()> {
    let mut values = vec![("ended_at", ended_at.into()), ("ended_by", ended_by.into())];
    values.extend(used_bytes.map(|used| ("used_bytes", used.into())));
    update(db, service_code, values).await
}

/// The panel's last figure, read just before the trial is removed.
pub async fn set_used(db: &Db, service_code: i64, used_bytes: i64) -> DbResult<()> {
    update(db, service_code, vec![("used_bytes", used_bytes.into())]).await
}

async fn update(db: &Db, service_code: i64, values: Vec<(&str, SqlValue)>) -> DbResult<()> {
    let mut conn = db.pool().acquire().await?;
    let filter = "WHERE service_code = ?";
    db::update::<TrialRecord>(db, &mut conn, values, filter, vec![service_code.into()]).await?;
    Ok(())
}

pub async fn get(db: &Db, service_code: i64) -> DbResult<Option<TrialRecord>> {
    let mut conn = db.pool().acquire().await?;
    let filter = "WHERE service_code = ?";
    fetch_model::<TrialRecord>(db, &mut conn, filter, vec![service_code.into()]).await
}
