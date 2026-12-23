use pgb_core::Db;
use pgb_core::time::now_secs;
use rand::Rng;
use serde_json::{Map, Value};

use crate::db::{self, DbResult, Model, SqlValue, fetch_model, fetch_models, for_update, placeholders};
use crate::models::ResellerAccount;
use crate::repo::reseller_events::{json_dumps_unicode, load_json_object};

pub const EXPIRABLE_STATUSES: [&str; 5] = ["active", "suspended", "paused", "usage_capped", "admin_paused"];
pub const AUTO_EXPIRE_STATUSES: [&str; 4] = ["active", "suspended", "paused", "usage_capped"];

fn random_account_code(wide: bool) -> i64 {
    let mut rng = rand::rng();
    if wide {
        rng.random_range(10_000_000..=99_999_999)
    } else {
        rng.random_range(100_000..=9_999_999)
    }
}

pub(crate) fn is_integrity_error(err: &sqlx::Error) -> bool {
    use sqlx::error::ErrorKind;
    err.as_database_error().is_some_and(|db_err| {
        matches!(
            db_err.kind(),
            ErrorKind::UniqueViolation
                | ErrorKind::ForeignKeyViolation
                | ErrorKind::NotNullViolation
                | ErrorKind::CheckViolation
        )
    })
}

fn with_insert_defaults<'a>(values: &[(&'a str, SqlValue)]) -> Vec<(&'a str, SqlValue)> {
    let mut out = values.to_vec();
    for (name, value) in [("pricing_mode", "fixed"), ("status", "active")] {
        if !out.iter().any(|(key, _)| *key == name) {
            out.push((name, value.into()));
        }
    }
    out
}

pub async fn create_account(db: &Db, values: Vec<(&str, SqlValue)>) -> Result<ResellerAccount, String> {
    if let Some((key, _)) = values
        .iter()
        .find(|(key, _)| ResellerAccount::column_kind(key).is_none())
    {
        return Err(format!(
            "'{key}' is an invalid keyword argument for ResellerAccount"
        ));
    }
    let mut values = with_insert_defaults(&values);
    let mut last_error: Option<sqlx::Error> = None;
    for attempt in 0..20 {
        if attempt > 0 {
            let code = SqlValue::from(random_account_code(attempt >= 19));
            match values.iter_mut().find(|(key, _)| *key == "code") {
                Some(slot) => slot.1 = code,
                None => values.push(("code", code)),
            }
        }
        let result: DbResult<ResellerAccount> = async {
            let mut tx = db.pool().begin().await?;
            db::insert::<ResellerAccount>(db, &mut tx, values.clone()).await?;
            let code = values.iter().find_map(|(key, value)| match (*key, value) {
                ("code", SqlValue::Int(code)) => *code,
                _ => None,
            });
            let account = fetch_model::<ResellerAccount>(db, &mut tx, "WHERE code = ?", vec![code.into()])
                .await?
                .ok_or(sqlx::Error::RowNotFound)?;
            tx.commit().await?;
            Ok(account)
        }
        .await;
        match result {
            Ok(account) => return Ok(account),
            Err(err) if is_integrity_error(&err) => last_error = Some(err),
            Err(err) => return Err(format!("Error creating reseller account: {err}")),
        }
    }
    Err(format!(
        "Error creating reseller account: {}",
        last_error
            .map(|err| err.to_string())
            .unwrap_or_else(|| "None".into())
    ))
}

pub async fn get_account(db: &Db, code: i64) -> Result<ResellerAccount, String> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<ResellerAccount>(db, &mut conn, "WHERE code = ?", vec![code.into()]).await
    };
    match result.await {
        Ok(Some(account)) => Ok(account),
        Ok(None) => Err("Account not found.".into()),
        Err(err) => Err(format!("Error getting account: {err}")),
    }
}

async fn list_where(db: &Db, tail: &str, binds: Vec<SqlValue>, error_message: &str) -> Vec<ResellerAccount> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<ResellerAccount>(db, &mut conn, tail, binds).await
    };
    match result.await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!("{error_message}: {err}");
            Vec::new()
        }
    }
}

pub async fn get_accounts_by_user(db: &Db, telegram_id: i64) -> Vec<ResellerAccount> {
    list_where(
        db,
        "WHERE telegram_id = ? ORDER BY createtime DESC",
        vec![telegram_id.into()],
        "Failed to list user reseller accounts",
    )
    .await
}

pub async fn get_accounts_by_status(db: &Db, status: &str) -> Vec<ResellerAccount> {
    list_where(
        db,
        "WHERE status = ?",
        vec![status.into()],
        "Failed to list reseller accounts by status",
    )
    .await
}

pub async fn get_billable_accounts(db: &Db, pricing_modes: &[&str]) -> Vec<ResellerAccount> {
    let tail = format!(
        "WHERE pricing_mode IN ({}) AND status = ?",
        placeholders(pricing_modes.len())
    );
    let mut binds: Vec<SqlValue> = pricing_modes.iter().map(|m| SqlValue::from(*m)).collect();
    binds.push("active".into());
    if pricing_modes.is_empty() {
        return list_where(
            db,
            "WHERE 1 != 1 AND status = ?",
            vec!["active".into()],
            "Failed to list billable reseller accounts",
        )
        .await;
    }
    list_where(db, &tail, binds, "Failed to list billable reseller accounts").await
}

pub async fn get_accounts_to_expire(db: &Db, now: i64) -> Vec<ResellerAccount> {
    let tail = format!(
        "WHERE expiration_time IS NOT NULL AND expiration_time <= ? AND status IN ({})",
        placeholders(AUTO_EXPIRE_STATUSES.len())
    );
    let mut binds = vec![SqlValue::from(now)];
    binds.extend(AUTO_EXPIRE_STATUSES.iter().map(|s| SqlValue::from(*s)));
    list_where(db, &tail, binds, "Failed to list expiring reseller accounts").await
}

pub async fn get_accounts_expiring_between(db: &Db, now: i64, until: i64) -> Vec<ResellerAccount> {
    let tail = format!(
        "WHERE expiration_time > ? AND expiration_time <= ? AND status IN ({})",
        placeholders(AUTO_EXPIRE_STATUSES.len())
    );
    let mut binds = vec![SqlValue::from(now), SqlValue::from(until)];
    binds.extend(AUTO_EXPIRE_STATUSES.iter().map(|s| SqlValue::from(*s)));
    list_where(
        db,
        &tail,
        binds,
        "Failed to list reseller accounts due for an expiry reminder",
    )
    .await
}

pub async fn get_accounts_for_grace_deletion(db: &Db, grace_before: i64) -> Vec<ResellerAccount> {
    list_where(
        db,
        "WHERE expiration_time IS NOT NULL AND expiration_time <= ? AND status = ?",
        vec![grace_before.into(), "expired".into()],
        "Failed to list grace-deletion reseller accounts",
    )
    .await
}

pub async fn get_accounts_missing_admin_id(db: &Db) -> Vec<ResellerAccount> {
    list_where(
        db,
        "WHERE panel_admin_id IS NULL",
        vec![],
        "Failed to list reseller accounts without admin id",
    )
    .await
}

pub async fn get_accounts_by_plan(db: &Db, plan_id: i64) -> Vec<ResellerAccount> {
    list_where(
        db,
        "WHERE plan_id = ?",
        vec![plan_id.into()],
        "Failed to list reseller accounts by plan",
    )
    .await
}

pub async fn get_by_panel_username(db: &Db, panel_code: i64, username: &str) -> Option<ResellerAccount> {
    let username = username.trim();
    if username.is_empty() {
        return None;
    }
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<ResellerAccount>(
            db,
            &mut conn,
            "WHERE panel_code = ? AND username = ?",
            vec![panel_code.into(), username.into()],
        )
        .await
    };
    match result.await {
        Ok(account) => account,
        Err(err) => {
            tracing::error!("Failed to get reseller account by panel username: {err}");
            None
        }
    }
}

pub async fn count_accounts_by_plan(db: &Db, plan_id: i64) -> i64 {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        db::fetch_int(
            db,
            &mut conn,
            "SELECT COUNT(*) FROM reseller_accounts WHERE plan_id = ?",
            vec![plan_id.into()],
        )
        .await
    };
    match result.await {
        Ok(count) => count.unwrap_or(0),
        Err(err) => {
            tracing::error!("Failed to count reseller accounts by plan: {err}");
            0
        }
    }
}

pub async fn delete_account(db: &Db, code: i64) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let deleted = db::delete::<ResellerAccount>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?;
        if deleted == 0 {
            return Ok(false);
        }
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    };
    match result.await {
        Ok(done) => done,
        Err(err) => {
            tracing::error!("Failed to delete reseller account: {err}");
            false
        }
    }
}

pub async fn update_account(db: &Db, code: i64, values: Vec<(&str, SqlValue)>) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let exists = fetch_model::<ResellerAccount>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?;
        if exists.is_none() {
            return Ok(false);
        }
        let set: Vec<_> = values
            .into_iter()
            .filter(|(key, _)| ResellerAccount::column_kind(key).is_some())
            .collect();
        db::update::<ResellerAccount>(db, &mut tx, set, "WHERE code = ?", vec![code.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    };
    match result.await {
        Ok(done) => done,
        Err(err) => {
            tracing::error!("Failed to update reseller account: {err}");
            false
        }
    }
}

pub async fn patch_billing_state(
    db: &Db,
    code: i64,
    updates: Option<&Map<String, Value>>,
    remove: &[&str],
    columns: Vec<(&str, SqlValue)>,
) -> Option<Map<String, Value>> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let tail = format!("WHERE code = ?{}", for_update(db.dialect()));
        let Some(account) = fetch_model::<ResellerAccount>(db, &mut tx, &tail, vec![code.into()]).await?
        else {
            return Ok(None);
        };
        let mut state = load_billing_state(account.billing_state.as_deref());
        for key in remove {
            state.shift_remove(*key);
        }
        if let Some(updates) = updates {
            for (key, value) in updates {
                state.insert(key.clone(), value.clone());
            }
        }
        let mut set = vec![("billing_state", SqlValue::from(dump_billing_state(&state)))];
        for (key, value) in columns {
            if ResellerAccount::column_kind(key).is_none() {
                continue;
            }
            set.retain(|(existing, _)| *existing != key);
            set.push((key, value));
        }
        db::update::<ResellerAccount>(db, &mut tx, set, "WHERE code = ?", vec![code.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Some(state))
    };
    match result.await {
        Ok(state) => state,
        Err(err) => {
            tracing::error!("Failed to patch reseller billing state: {err}");
            None
        }
    }
}

pub async fn reset_billing_clock(
    db: &Db,
    code: i64,
    now: Option<i64>,
    columns: Vec<(&str, SqlValue)>,
) -> bool {
    let stamp = now.unwrap_or_else(now_secs);
    let mut updates = Map::new();
    updates.insert("last_billed_at".into(), Value::from(stamp));
    patch_billing_state(db, code, Some(&updates), &[], columns)
        .await
        .is_some()
}

pub fn generate_unique_code() -> i64 {
    random_account_code(false)
}

pub fn load_billing_state(raw: Option<&str>) -> Map<String, Value> {
    load_json_object(raw)
}

pub fn dump_billing_state(data: &Map<String, Value>) -> String {
    json_dumps_unicode(&Value::Object(data.clone()))
}
