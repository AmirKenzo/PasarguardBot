use std::collections::HashMap;

use pgb_core::Db;
use sqlx::AnyConnection;

use crate::db::{self, DbResult, SqlValue, fetch_models};
use crate::models::PendingConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundConfig {
    pub panel_userid: i64,
    pub username: String,
    pub telegram_id: i64,
}

impl FoundConfig {
    pub fn matches(&self, row: &PendingConfig) -> bool {
        self.panel_userid == row.panel_userid
            && self.username == row.username
            && self.telegram_id == row.telegram_id
    }
}

pub async fn list(db: &Db, panel_code: i64) -> DbResult<Vec<PendingConfig>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<PendingConfig>(
        db,
        &mut conn,
        "WHERE panel_code = ? ORDER BY approved, id",
        vec![panel_code.into()],
    )
    .await
}

pub async fn list_ready(db: &Db, panel_code: i64) -> DbResult<Vec<PendingConfig>> {
    let mut conn = db.pool().acquire().await?;
    let tail = "WHERE panel_code = ? AND approved = 1 \
                AND telegram_id IN (SELECT known.id FROM user AS known) ORDER BY telegram_id, id";
    fetch_models::<PendingConfig>(db, &mut conn, tail, vec![panel_code.into()]).await
}

pub async fn sync(db: &Db, panel_code: i64, found: &[FoundConfig]) -> DbResult<u64> {
    let mut wanted: HashMap<i64, &FoundConfig> =
        found.iter().map(|config| (config.panel_userid, config)).collect();
    let mut tx = db.pool().begin().await?;
    let tail = format!("WHERE panel_code = ?{}", db::for_update(db.dialect()));
    let rows = fetch_models::<PendingConfig>(db, &mut tx, &tail, vec![panel_code.into()]).await?;
    for row in &rows {
        if wanted
            .get(&row.panel_userid)
            .is_some_and(|config| config.matches(row))
        {
            wanted.remove(&row.panel_userid);
        } else {
            remove(db, &mut tx, row.id).await?;
        }
    }
    let mut added = 0;
    for config in found
        .iter()
        .filter(|config| wanted.contains_key(&config.panel_userid))
    {
        let values = vec![
            ("panel_code", panel_code.into()),
            ("panel_userid", config.panel_userid.into()),
            ("username", config.username.as_str().into()),
            ("telegram_id", config.telegram_id.into()),
            ("approved", false.into()),
        ];
        db::insert::<PendingConfig>(db, &mut tx, values).await?;
        added += 1;
    }
    tx.commit().await?;
    Ok(added)
}

pub async fn approve_up_to(db: &Db, panel_code: i64, max_id: i64) -> DbResult<u64> {
    let mut tx = db.pool().begin().await?;
    let approved = db::update::<PendingConfig>(
        db,
        &mut tx,
        vec![("approved", true.into())],
        "WHERE panel_code = ? AND id <= ? AND approved = 0",
        vec![panel_code.into(), max_id.into()],
    )
    .await?;
    tx.commit().await?;
    Ok(approved)
}

pub async fn clear(db: &Db, panel_code: i64) -> DbResult<u64> {
    let mut tx = db.pool().begin().await?;
    let removed =
        db::delete::<PendingConfig>(db, &mut tx, "WHERE panel_code = ?", vec![panel_code.into()]).await?;
    tx.commit().await?;
    Ok(removed)
}

pub async fn remove(db: &Db, conn: &mut AnyConnection, id: i64) -> DbResult<u64> {
    db::delete::<PendingConfig>(db, conn, "WHERE id = ?", vec![id.into()]).await
}

pub async fn claim(db: &Db, conn: &mut AnyConnection, row: &PendingConfig) -> DbResult<bool> {
    let binds: Vec<SqlValue> = vec![row.id.into(), row.telegram_id.into()];
    let tail = "WHERE id = ? AND telegram_id = ? AND approved = 1";
    Ok(db::delete::<PendingConfig>(db, conn, tail, binds).await? == 1)
}
