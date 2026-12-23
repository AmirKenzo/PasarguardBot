use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use pgb_core::Db;

use crate::db::{self, DbResult, fetch_model, fetch_models};
use crate::models::Channel;

const CHANNEL_LIST_TTL: Duration = Duration::from_secs(60);

type ListCache = Mutex<Option<(Instant, Vec<Channel>)>>;

fn list_cache() -> &'static ListCache {
    static CACHE: OnceLock<ListCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub fn invalidate_channel_list_cache() {
    if let Ok(mut cache) = list_cache().lock() {
        *cache = None;
    }
}

pub async fn add_or_update_channel(db: &Db, channel_id: i64, link: &str, title: &str) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let existing = fetch_model::<Channel>(db, &mut tx, "WHERE id = ?", vec![channel_id.into()]).await?;
        if existing.is_some() {
            db::update::<Channel>(
                db,
                &mut tx,
                vec![("link", link.into()), ("title", title.into())],
                "WHERE id = ?",
                vec![channel_id.into()],
            )
            .await?;
            tracing::debug!("Channel updated channel_id={channel_id}");
        } else {
            db::insert::<Channel>(
                db,
                &mut tx,
                vec![
                    ("id", channel_id.into()),
                    ("link", link.into()),
                    ("title", title.into()),
                ],
            )
            .await?;
            tracing::debug!("Channel added channel_id={channel_id}");
        }
        tx.commit().await
    };
    match result.await {
        Ok(()) => {
            invalidate_channel_list_cache();
            tracing::debug!("Channel saved channel_id={channel_id}");
            true
        }
        Err(err) => {
            tracing::error!("Channel DB commit failed channel_id={channel_id}: {err}");
            false
        }
    }
}

pub async fn delete_channel(db: &Db, channel_id: i64) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<Channel>(db, &mut tx, "WHERE id = ?", vec![channel_id.into()])
            .await?
            .is_none()
        {
            return DbResult::Ok(false);
        }
        db::delete::<Channel>(db, &mut tx, "WHERE id = ?", vec![channel_id.into()]).await?;
        tx.commit().await?;
        Ok(true)
    };
    match result.await {
        Ok(true) => {
            invalidate_channel_list_cache();
            tracing::debug!("Channel deleted channel_id={channel_id}");
            true
        }
        Ok(false) => {
            tracing::debug!("Channel not found for delete channel_id={channel_id}");
            false
        }
        Err(err) => {
            tracing::error!("Channel DB commit failed channel_id={channel_id}: {err}");
            false
        }
    }
}

pub async fn get_channel(db: &Db, channel_id: i64) -> DbResult<Option<Channel>> {
    let mut conn = db.pool().acquire().await?;
    let channel = fetch_model::<Channel>(db, &mut conn, "WHERE id = ?", vec![channel_id.into()]).await?;
    if channel.is_none() {
        tracing::debug!("Channel not found channel_id={channel_id}");
    }
    Ok(channel)
}

pub async fn get_all_channels(db: &Db) -> DbResult<Vec<Channel>> {
    let now = Instant::now();
    if let Ok(cache) = list_cache().lock()
        && let Some((at, rows)) = cache.as_ref()
        && now.duration_since(*at) <= CHANNEL_LIST_TTL
    {
        return Ok(rows.clone());
    }
    let mut conn = db.pool().acquire().await?;
    let rows = fetch_models::<Channel>(db, &mut conn, "", vec![]).await?;
    if let Ok(mut cache) = list_cache().lock() {
        *cache = Some((now, rows.clone()));
    }
    Ok(rows)
}
