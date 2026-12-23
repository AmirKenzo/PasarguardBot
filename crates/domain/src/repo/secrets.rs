use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

use pgb_core::Db;
use rand::RngCore;

use crate::db::{self, DbResult, Model, SqlValue, fetch_models, placeholders, quote};
use crate::models::consts::secrets::{SECRET_CRYPTO_KEY, SECRET_NAMES, SECRET_WEBHOOK};
use crate::models::{Panels, ResellerAccount, Secret, User};

fn cache() -> &'static RwLock<HashMap<String, String>> {
    static CACHE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached(name: &str) -> Option<String> {
    cache()
        .read()
        .ok()
        .and_then(|map| map.get(name).cloned())
        .filter(|value| !value.is_empty())
}

fn store(name: &str, value: &str) {
    if let Ok(mut map) = cache().write() {
        map.insert(name.to_string(), value.to_string());
    }
}

pub fn generate_secret_value() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("{0} is not loaded; call ensure_secrets() at boot")]
    NotLoaded(&'static str),
    #[error("Unknown secret: {0}")]
    Unknown(String),
    #[error(
        "crypto_key is missing from the secrets table but {0} still holds data encrypted with it; \
         restore the original key (from a database backup) and start again"
    )]
    CryptoKeyLost(&'static str),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

pub fn get_crypto_key() -> Result<String, SecretError> {
    cached(SECRET_CRYPTO_KEY).ok_or(SecretError::NotLoaded(SECRET_CRYPTO_KEY))
}

pub fn get_webhook_secret() -> Result<String, SecretError> {
    cached(SECRET_WEBHOOK).ok_or(SecretError::NotLoaded(SECRET_WEBHOOK))
}

pub fn get_sms_webhook_secret() -> String {
    cache()
        .read()
        .ok()
        .and_then(|map| map.get("sms_webhook_secret").cloned())
        .unwrap_or_default()
}

// A new key cannot read what the lost one encrypted, so it must never replace it silently.
async fn encrypted_table(db: &Db, conn: &mut sqlx::AnyConnection) -> DbResult<Option<&'static str>> {
    for (table, column) in [
        (Panels::TABLE, "password"),
        (ResellerAccount::TABLE, "password_encrypted"),
        (User::TABLE, "api_key_encrypted"),
    ] {
        let sql = format!(
            "SELECT COUNT(*) FROM {} WHERE {column} IS NOT NULL AND {column} <> ''",
            quote(db.dialect(), table)
        );
        if db::fetch_int(db, conn, &sql, Vec::new()).await?.unwrap_or(0) > 0 {
            return Ok(Some(table));
        }
    }
    Ok(None)
}

pub async fn ensure_secrets(db: &Db) -> Result<(), SecretError> {
    let result: Result<(), SecretError> = async {
        let mut tx = db.pool().begin().await?;
        let tail = format!("WHERE name IN ({})", placeholders(SECRET_NAMES.len()));
        let binds = SECRET_NAMES.iter().map(|name| SqlValue::from(*name)).collect();
        let rows = fetch_models::<Secret>(db, &mut tx, &tail, binds).await?;
        let existing: HashMap<&str, &Secret> = rows.iter().map(|row| (row.name.as_str(), row)).collect();
        let mut created = false;
        for name in SECRET_NAMES {
            let row = existing.get(name);
            if let Some(row) = row.filter(|row| !row.value.trim().is_empty()) {
                store(name, &row.value);
                continue;
            }
            if name == SECRET_CRYPTO_KEY
                && let Some(table) = encrypted_table(db, &mut tx).await?
            {
                return Err(SecretError::CryptoKeyLost(table));
            }
            let value = generate_secret_value();
            match row {
                None => {
                    db::insert::<Secret>(
                        db,
                        &mut tx,
                        vec![("name", name.into()), ("value", value.as_str().into())],
                    )
                    .await?;
                }
                Some(row) => {
                    db::update::<Secret>(
                        db,
                        &mut tx,
                        vec![("value", value.as_str().into())],
                        "WHERE id = ?",
                        vec![row.id.into()],
                    )
                    .await?;
                }
            }
            store(name, &value);
            created = true;
            tracing::warn!("Generated random secret for missing DB row: {name}");
        }
        if created {
            tx.commit().await?;
        }
        Ok(())
    }
    .await;
    if let Err(err) = &result {
        tracing::error!("Error ensuring secrets: {err}");
    }
    result
}

pub async fn rotate(db: &Db, name: &str) -> Result<String, SecretError> {
    if !SECRET_NAMES.contains(&name) {
        return Err(SecretError::Unknown(name.to_string()));
    }
    let value = generate_secret_value();
    let result: DbResult<()> = async {
        let mut tx = db.pool().begin().await?;
        let updated = db::update::<Secret>(
            db,
            &mut tx,
            vec![("value", value.as_str().into())],
            "WHERE name = ?",
            vec![name.into()],
        )
        .await?;
        if updated == 0 {
            db::insert::<Secret>(
                db,
                &mut tx,
                vec![("name", name.into()), ("value", value.as_str().into())],
            )
            .await?;
        }
        tx.commit().await
    }
    .await;
    if let Err(err) = result {
        tracing::error!("Error rotating secret {name}: {err}");
        return Err(err.into());
    }
    store(name, &value);
    tracing::warn!("Secret rotated: {name}");
    Ok(value)
}
