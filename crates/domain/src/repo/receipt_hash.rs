use pgb_core::Db;
use pgb_core::time::now_secs;

use crate::db::{self, DbResult, SqlValue};
use crate::models::ReceiptHash;
use crate::repo::cryptopayments::shared::is_integrity_error;

pub async fn try_insert(db: &Db, phash: &str, user_id: i64) -> DbResult<Option<ReceiptHash>> {
    let created_at = now_secs();
    let mut tx = db.pool().begin().await?;
    let inserted = db::insert::<ReceiptHash>(
        db,
        &mut tx,
        vec![
            ("phash", phash.into()),
            ("transaction_id", SqlValue::null_int()),
            ("user_id", user_id.into()),
            ("created_at", created_at.into()),
        ],
    )
    .await;
    let id = match inserted {
        Ok(id) => id,
        Err(err) if is_integrity_error(&err) => {
            tx.rollback().await?;
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    match tx.commit().await {
        Ok(()) => {}
        Err(err) if is_integrity_error(&err) => return Ok(None),
        Err(err) => return Err(err),
    }
    Ok(Some(ReceiptHash {
        id: id.unwrap_or_default(),
        phash: phash.to_string(),
        transaction_id: None,
        user_id,
        created_at,
    }))
}

pub async fn register_receipt_phash(db: &Db, phash: Option<&str>, user_id: i64) -> (bool, Option<String>) {
    let Some(phash) = phash.filter(|p| !p.is_empty()) else {
        tracing::warn!("Receipt duplicate check skipped for user {user_id}: image could not be hashed");
        return (false, None);
    };
    match try_insert(db, phash, user_id).await {
        Ok(Some(_)) => (false, Some(phash.to_string())),
        Ok(None) => (true, Some(phash.to_string())),
        Err(err) => {
            tracing::error!("Receipt duplicate check skipped for user {user_id}: hash lookup failed: {err}");
            (false, None)
        }
    }
}

pub async fn update_transaction_id(db: &Db, phash: &str, transaction_id: i64) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    let updated = db::update::<ReceiptHash>(
        db,
        &mut tx,
        vec![("transaction_id", transaction_id.into())],
        "WHERE phash = ?",
        vec![phash.into()],
    )
    .await?;
    tx.commit().await?;
    Ok(updated > 0)
}

pub async fn delete_by_transaction_id(db: &Db, transaction_id: i64) -> DbResult<u64> {
    let mut tx = db.pool().begin().await?;
    let deleted = db::delete::<ReceiptHash>(
        db,
        &mut tx,
        "WHERE transaction_id = ?",
        vec![transaction_id.into()],
    )
    .await?;
    tx.commit().await?;
    Ok(deleted)
}
