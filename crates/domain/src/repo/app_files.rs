use pgb_core::Db;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models};
use crate::models::AppFile;

fn utcnow_text() -> String {
    chrono::Utc::now()
        .naive_utc()
        .format("%Y-%m-%d %H:%M:%S%.6f")
        .to_string()
}

#[allow(clippy::too_many_arguments)]
pub async fn create_app_file(
    db: &Db,
    app_key: &str,
    file_name: &str,
    file_url: &str,
    message_id: i64,
    chat_id: i64,
    topic_id: Option<i64>,
    tag_name: Option<&str>,
    file_size_mb: Option<f64>,
) -> DbResult<AppFile> {
    let now = utcnow_text();
    let mut tx = db.pool().begin().await?;
    let id = db::insert::<AppFile>(
        db,
        &mut tx,
        vec![
            ("app_key", app_key.into()),
            ("file_name", file_name.into()),
            ("file_url", file_url.into()),
            ("message_id", message_id.into()),
            ("chat_id", chat_id.into()),
            ("topic_id", topic_id.into()),
            ("tag_name", tag_name.into()),
            ("file_size_mb", file_size_mb.into()),
            ("created_at", now.clone().into()),
            ("updated_at", now.into()),
        ],
    )
    .await?
    .ok_or(sqlx::Error::RowNotFound)?;
    let file = fetch_model::<AppFile>(db, &mut tx, "WHERE id = ?", vec![id.into()])
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    tx.commit().await?;
    Ok(file)
}

pub async fn get_app_files_by_key(db: &Db, app_key: &str) -> DbResult<Vec<AppFile>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<AppFile>(
        db,
        &mut conn,
        "WHERE app_key = ? ORDER BY created_at DESC",
        vec![app_key.into()],
    )
    .await
}

pub async fn update_app_file(
    db: &Db,
    app_file_id: i64,
    message_id: Option<i64>,
    chat_id: Option<i64>,
    topic_id: Option<i64>,
    tag_name: Option<&str>,
    file_size_mb: Option<f64>,
) -> DbResult<Option<AppFile>> {
    let mut tx = db.pool().begin().await?;
    if fetch_model::<AppFile>(db, &mut tx, "WHERE id = ?", vec![app_file_id.into()])
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let mut set: Vec<(&str, SqlValue)> = Vec::new();
    if let Some(value) = message_id {
        set.push(("message_id", value.into()));
    }
    if let Some(value) = chat_id {
        set.push(("chat_id", value.into()));
    }
    if let Some(value) = topic_id {
        set.push(("topic_id", value.into()));
    }
    if let Some(value) = tag_name {
        set.push(("tag_name", value.into()));
    }
    if let Some(value) = file_size_mb {
        set.push(("file_size_mb", value.into()));
    }
    set.push(("updated_at", utcnow_text().into()));
    db::update::<AppFile>(db, &mut tx, set, "WHERE id = ?", vec![app_file_id.into()]).await?;
    let file = fetch_model::<AppFile>(db, &mut tx, "WHERE id = ?", vec![app_file_id.into()]).await?;
    tx.commit().await?;
    Ok(file)
}

pub async fn delete_app_file(db: &Db, app_file_id: i64) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    let deleted = db::delete::<AppFile>(db, &mut tx, "WHERE id = ?", vec![app_file_id.into()]).await?;
    tx.commit().await?;
    Ok(deleted > 0)
}

pub async fn delete_app_files_by_key(db: &Db, app_key: &str) -> DbResult<u64> {
    let mut tx = db.pool().begin().await?;
    let deleted = db::delete::<AppFile>(db, &mut tx, "WHERE app_key = ?", vec![app_key.into()]).await?;
    tx.commit().await?;
    Ok(deleted)
}

pub async fn delete_app_files_by_key_except_tag(
    db: &Db,
    app_key: &str,
    keep_tag_name: &str,
) -> DbResult<u64> {
    let mut tx = db.pool().begin().await?;
    let deleted = db::delete::<AppFile>(
        db,
        &mut tx,
        "WHERE app_key = ? AND tag_name != ?",
        vec![app_key.into(), keep_tag_name.into()],
    )
    .await?;
    tx.commit().await?;
    Ok(deleted)
}
