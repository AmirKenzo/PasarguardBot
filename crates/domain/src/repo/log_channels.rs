use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use pgb_core::Db;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models, get_i64, get_opt_i64};
use crate::models::LogChannel;

const DEST_CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct LogDestination {
    pub chat_id: i64,
    pub topic_id: Option<i64>,
}

type DestCache = Mutex<HashMap<String, (Instant, Option<LogDestination>)>>;

fn dest_cache() -> &'static DestCache {
    static CACHE: OnceLock<DestCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub fn invalidate_log_channel_dest_cache(log_type: Option<&str>) {
    if let Ok(mut cache) = dest_cache().lock() {
        match log_type {
            Some(log_type) => {
                cache.remove(log_type);
            }
            None => cache.clear(),
        }
    }
}

pub async fn create_or_update_log_channel(
    db: &Db,
    log_type: &str,
    destination_type: &str,
    chat_id: i64,
    topic_id: Option<i64>,
    description: Option<&str>,
    is_active: bool,
) -> DbResult<LogChannel> {
    let mut tx = db.pool().begin().await?;
    let existing = fetch_models::<LogChannel>(
        db,
        &mut tx,
        "WHERE log_type = ? AND is_active = ? LIMIT 2",
        vec![log_type.into(), true.into()],
    )
    .await?;
    if existing.len() > 1 {
        return Err(sqlx::Error::Protocol(
            "Multiple rows were found when one or none was required".into(),
        ));
    }
    let values: Vec<(&str, SqlValue)> = vec![
        ("destination_type", destination_type.into()),
        ("chat_id", chat_id.into()),
        ("topic_id", topic_id.into()),
        ("description", description.into()),
        ("is_active", is_active.into()),
    ];
    let channel = match existing.into_iter().next() {
        Some(channel) => {
            db::update::<LogChannel>(db, &mut tx, values, "WHERE id = ?", vec![channel.id.into()]).await?;
            LogChannel {
                destination_type: destination_type.to_string(),
                chat_id,
                topic_id,
                description: description.map(str::to_string),
                is_active,
                ..channel
            }
        }
        None => {
            let mut insert = vec![("log_type", SqlValue::from(log_type))];
            insert.extend(values);
            let id = db::insert::<LogChannel>(db, &mut tx, insert)
                .await?
                .ok_or(sqlx::Error::RowNotFound)?;
            LogChannel {
                id,
                log_type: log_type.to_string(),
                destination_type: destination_type.to_string(),
                chat_id,
                topic_id,
                is_active,
                description: description.map(str::to_string),
            }
        }
    };
    tx.commit().await?;
    invalidate_log_channel_dest_cache(Some(log_type));
    Ok(channel)
}

pub async fn get_all_log_channels(db: &Db) -> DbResult<Vec<LogChannel>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<LogChannel>(db, &mut conn, "ORDER BY log_type", vec![]).await
}

pub async fn delete_log_channel(db: &Db, log_channel_id: i64) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    let Some(channel) =
        fetch_model::<LogChannel>(db, &mut tx, "WHERE id = ?", vec![log_channel_id.into()]).await?
    else {
        return Ok(false);
    };
    db::delete::<LogChannel>(db, &mut tx, "WHERE id = ?", vec![log_channel_id.into()]).await?;
    tx.commit().await?;
    invalidate_log_channel_dest_cache(Some(&channel.log_type));
    Ok(true)
}

pub async fn get_log_channel_destination(db: &Db, log_type: &str) -> DbResult<Option<LogDestination>> {
    if let Ok(cache) = dest_cache().lock()
        && let Some((at, dest)) = cache.get(log_type)
        && at.elapsed() <= DEST_CACHE_TTL
    {
        return Ok(*dest);
    }
    let now = Instant::now();
    let row = sqlx::query(&db.sql(
        "SELECT log_channels.chat_id, log_channels.topic_id FROM log_channels \
         WHERE log_channels.log_type = ? AND log_channels.is_active = ?",
    ))
    .bind(log_type)
    .bind(true)
    .fetch_optional(db.pool())
    .await?;
    let dest = match row {
        Some(row) => Some(LogDestination {
            chat_id: get_i64(&row, "chat_id")?,
            topic_id: get_opt_i64(&row, "topic_id")?,
        }),
        None => None,
    };
    if let Ok(mut cache) = dest_cache().lock() {
        cache.insert(log_type.to_string(), (now, dest));
    }
    Ok(dest)
}

pub async fn resolve_send_target(
    db: &Db,
    log_type: &str,
    log_channel: Option<i64>,
) -> DbResult<Option<(i64, Option<i64>)>> {
    if let Some(dest) = get_log_channel_destination(db, log_type).await? {
        return Ok(Some((dest.chat_id, dest.topic_id.filter(|topic| *topic != 0))));
    }
    Ok(log_channel.map(|channel| (channel, None)))
}
