use pgb_core::Db;

use crate::db::{self, DbResult, fetch_model, fetch_models, quote};
use crate::models::Wallet;

fn type_filter(db: &Db) -> String {
    format!("WHERE {} = ?", quote(db.dialect(), "type"))
}

pub async fn create_wallet(
    db: &Db,
    address: &str,
    wallet_type: &str,
    api_key: Option<&str>,
) -> Option<Wallet> {
    let wallet_type = wallet_type.to_uppercase();
    if get_wallet_by_type(db, &wallet_type).await.is_some() {
        return None;
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let id = db::insert::<Wallet>(
            db,
            &mut tx,
            vec![
                ("address", address.into()),
                ("type", wallet_type.as_str().into()),
                ("api_key", api_key.into()),
            ],
        )
        .await?;
        tx.commit().await?;
        DbResult::Ok(id)
    };
    match result.await {
        Ok(id) => Some(Wallet {
            id: id.unwrap_or_default(),
            address: address.to_string(),
            r#type: wallet_type,
            api_key: api_key.map(str::to_string),
        }),
        Err(err) => {
            tracing::error!("Error creating wallet: {err}");
            None
        }
    }
}

pub async fn get_all_wallets(db: &Db) -> Vec<Wallet> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<Wallet>(db, &mut conn, "", vec![]).await
    };
    match result.await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!("Error retrieving wallets: {err}");
            Vec::new()
        }
    }
}

pub async fn get_wallet_by_type(db: &Db, wallet_type: &str) -> Option<Wallet> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<Wallet>(
            db,
            &mut conn,
            &type_filter(db),
            vec![wallet_type.to_uppercase().into()],
        )
        .await
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::error!("Error retrieving wallet by type: {err}");
            None
        }
    }
}

pub async fn get_wallet_by_id(db: &Db, wallet_id: i64) -> Option<Wallet> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<Wallet>(db, &mut conn, "WHERE id = ?", vec![wallet_id.into()]).await
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::error!("Error retrieving wallet by id: {err}");
            None
        }
    }
}

pub async fn update_wallet(
    db: &Db,
    wallet_id: i64,
    address: Option<&str>,
    wallet_type: Option<&str>,
    api_key: Option<&str>,
) -> Option<Wallet> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let Some(wallet) = fetch_model::<Wallet>(db, &mut tx, "WHERE id = ?", vec![wallet_id.into()]).await?
        else {
            return DbResult::Ok(None);
        };
        let wallet_type = wallet_type.map(str::to_uppercase);
        let mut set = Vec::new();
        if let Some(address) = address {
            set.push(("address", address.into()));
        }
        if let Some(wallet_type) = &wallet_type {
            set.push(("type", wallet_type.as_str().into()));
        }
        if let Some(api_key) = api_key {
            set.push(("api_key", api_key.into()));
        }
        db::update::<Wallet>(db, &mut tx, set, "WHERE id = ?", vec![wallet_id.into()]).await?;
        tx.commit().await?;
        Ok(Some(Wallet {
            address: address.map_or(wallet.address, str::to_string),
            r#type: wallet_type.unwrap_or(wallet.r#type),
            api_key: api_key.map(str::to_string).or(wallet.api_key),
            ..wallet
        }))
    };
    match result.await {
        Ok(row) => row,
        Err(err) => {
            tracing::error!("Error updating wallet: {err}");
            None
        }
    }
}

pub async fn delete_wallet(db: &Db, wallet_id: i64) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<Wallet>(db, &mut tx, "WHERE id = ?", vec![wallet_id.into()])
            .await?
            .is_none()
        {
            return DbResult::Ok(false);
        }
        db::delete::<Wallet>(db, &mut tx, "WHERE id = ?", vec![wallet_id.into()]).await?;
        tx.commit().await?;
        Ok(true)
    };
    match result.await {
        Ok(deleted) => deleted,
        Err(err) => {
            tracing::error!("Error deleting wallet: {err}");
            false
        }
    }
}
