use std::sync::{Arc, OnceLock, RwLock};

use pgb_core::Db;
use serde_json::Value;

use crate::db::{self, DbResult, SqlValue, fetch_models};
use crate::models::Settings;
use crate::settings::{default_settings_sections, resolve_settings_update};

type Cached = Option<Option<Arc<Settings>>>;

fn cache() -> &'static RwLock<Cached> {
    static CACHE: OnceLock<RwLock<Cached>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(None))
}

pub fn invalidate_settings_cache() {
    if let Ok(mut guard) = cache().write() {
        *guard = None;
    }
}

async fn load_row(db: &Db) -> DbResult<Option<Settings>> {
    let mut conn = db.pool().acquire().await?;
    let rows = fetch_models::<Settings>(db, &mut conn, "", vec![]).await?;
    if rows.len() > 1 {
        return Err(sqlx::Error::Protocol(
            "Multiple rows were found when one or none was required".into(),
        ));
    }
    Ok(rows.into_iter().next())
}

pub async fn get_settings(db: &Db) -> Option<Arc<Settings>> {
    if let Ok(guard) = cache().read()
        && let Some(cached) = guard.as_ref()
    {
        return cached.clone();
    }
    match load_row(db).await {
        Ok(row) => {
            let row = row.map(Arc::new);
            if let Ok(mut guard) = cache().write() {
                *guard = Some(row.clone());
            }
            row
        }
        Err(err) => {
            tracing::error!("Error retrieving settings: {err}");
            None
        }
    }
}

fn section_values(sections: Vec<(&'static str, Value)>) -> Vec<(&'static str, SqlValue)> {
    sections
        .into_iter()
        .map(|(column, value)| (column, SqlValue::json(&value)))
        .collect()
}

pub async fn add_default_settings(db: &Db) {
    let result: DbResult<()> = async {
        let mut tx = db.pool().begin().await?;
        let rows = fetch_models::<Settings>(db, &mut tx, "", vec![]).await?;
        if rows.len() > 1 {
            return Err(sqlx::Error::Protocol(
                "Multiple rows were found when one or none was required".into(),
            ));
        }
        if rows.is_empty() {
            let sections = default_settings_sections()
                .into_iter()
                .map(|(column, map)| (column, Value::Object(map)))
                .collect();
            db::insert::<Settings>(db, &mut tx, section_values(sections)).await?;
            tx.commit().await?;
            invalidate_settings_cache();
        }
        Ok(())
    }
    .await;
    if let Err(err) = result {
        tracing::error!("Error adding default settings: {err}");
    }
}

pub async fn add_setting(db: &Db, updates: &[(&str, Value)]) -> Option<i64> {
    let mut sections: Vec<(&'static str, Value)> = default_settings_sections()
        .into_iter()
        .map(|(column, map)| (column, Value::Object(map)))
        .collect();
    for (column, value) in resolve_settings_update(None, updates) {
        if let Some(slot) = sections.iter_mut().find(|(c, _)| *c == column) {
            slot.1 = value;
        }
    }
    let result: DbResult<Option<i64>> = async {
        let mut tx = db.pool().begin().await?;
        let id = db::insert::<Settings>(db, &mut tx, section_values(sections)).await?;
        tx.commit().await?;
        Ok(id)
    }
    .await;
    match result {
        Ok(id) => {
            invalidate_settings_cache();
            id
        }
        Err(err) => {
            tracing::error!("Error adding setting: {err}");
            None
        }
    }
}

pub async fn update_setting(db: &Db, setting_id: i64, updates: &[(&str, Value)]) -> Option<Settings> {
    let result: DbResult<Option<Settings>> = async {
        let mut tx = db.pool().begin().await?;
        let tail = "WHERE id = ?";
        let locked = format!("{tail}{}", db::for_update(db.dialect()));
        let Some(current) =
            db::fetch_model::<Settings>(db, &mut tx, &locked, vec![setting_id.into()]).await?
        else {
            return Ok(None);
        };
        let columns = resolve_settings_update(Some(&current), updates);
        db::update::<Settings>(
            db,
            &mut tx,
            section_values(columns),
            tail,
            vec![setting_id.into()],
        )
        .await?;
        let row = db::fetch_model::<Settings>(db, &mut tx, tail, vec![setting_id.into()]).await?;
        tx.commit().await?;
        Ok(row)
    }
    .await;
    match result {
        Ok(Some(row)) => {
            invalidate_settings_cache();
            Some(row)
        }
        Ok(None) => None,
        Err(err) => {
            tracing::error!("Error updating setting: {err}");
            None
        }
    }
}
