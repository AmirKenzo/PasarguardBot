use pgb_core::Db;

use crate::db::{self, DbResult, fetch_model, fetch_models};
use crate::models::ManualCard;

pub async fn add_card(db: &Db, number: &str, name: &str, active: bool) -> Option<ManualCard> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        if active {
            sqlx::query(&db.sql("UPDATE manual_cards SET active = ?"))
                .bind(false)
                .execute(&mut *tx)
                .await?;
        }
        let id = db::insert::<ManualCard>(
            db,
            &mut tx,
            vec![
                ("number", number.into()),
                ("name", name.into()),
                ("active", active.into()),
            ],
        )
        .await?;
        tx.commit().await?;
        DbResult::Ok(id)
    };
    match result.await {
        Ok(id) => Some(ManualCard {
            id: id.unwrap_or_default(),
            number: number.to_string(),
            name: name.to_string(),
            active: Some(active),
        }),
        Err(_) => None,
    }
}

pub async fn get_all_cards(db: &Db) -> DbResult<Vec<ManualCard>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<ManualCard>(db, &mut conn, "", vec![]).await
}

pub async fn set_active(db: &Db, card_id: i64) -> DbResult<Option<ManualCard>> {
    let mut tx = db.pool().begin().await?;
    let cards = fetch_models::<ManualCard>(db, &mut tx, "", vec![]).await?;
    sqlx::query(&db.sql("UPDATE manual_cards SET active = ? WHERE id != ?"))
        .bind(false)
        .bind(card_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(&db.sql("UPDATE manual_cards SET active = ? WHERE id = ?"))
        .bind(true)
        .bind(card_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(cards
        .into_iter()
        .find(|card| card.id == card_id)
        .map(|card| ManualCard {
            active: Some(true),
            ..card
        }))
}

pub async fn delete_card(db: &Db, card_id: i64) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    if fetch_model::<ManualCard>(db, &mut tx, "WHERE id = ?", vec![card_id.into()])
        .await?
        .is_none()
    {
        return Ok(false);
    }
    db::delete::<ManualCard>(db, &mut tx, "WHERE id = ?", vec![card_id.into()]).await?;
    tx.commit().await?;
    Ok(true)
}
