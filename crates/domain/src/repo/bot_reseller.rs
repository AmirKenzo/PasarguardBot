use std::collections::{BTreeSet, HashMap};

use pgb_core::Db;
use pgb_core::time::now_secs;
use serde_json::Value;

use crate::db::{
    self, DbResult, Model, SqlValue, fetch_model, fetch_models, float_aggregate, for_update, get_opt_f64_at,
    get_opt_i64, get_opt_i64_at, int_aggregate, placeholders, quote,
};
use crate::models::consts::bot_reseller::{
    GRANT_APPROVED, GRANT_PENDING, GRANT_REJECTED, GRANT_REVOKED, RESELLER_ACTIVE,
};
use crate::models::{
    BotReseller, BotResellerGrant, BotResellerService, BotResellerUsageHourly, BotResellerUser, User,
};
use crate::repo::reseller_accounts::is_integrity_error;
use crate::repo::wallet_ledger::{self, Change, Reason};

pub const GB: i64 = 1024 * 1024 * 1024;

fn hour_of(ts: i64) -> i64 {
    ts - ts.rem_euclid(3600)
}

fn round6(value: f64) -> f64 {
    format!("{value:.6}").parse().unwrap_or(value)
}

pub fn load_group_ids(raw: Option<&str>) -> Vec<i64> {
    let text = raw.filter(|text| !text.is_empty()).unwrap_or("[]");
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let value = match item {
            Value::Number(n) => match n.as_i64() {
                Some(v) => v,
                None => match n.as_f64() {
                    Some(f) if f.is_finite() => f.trunc() as i64,
                    _ => return Vec::new(),
                },
            },
            Value::Bool(flag) => i64::from(flag),
            Value::String(text) => match text.trim().parse::<i64>() {
                Ok(v) => v,
                Err(_) => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        out.push(value);
    }
    out
}

pub fn usage_delta(counter: i64, baseline: i64) -> i64 {
    let counter = counter.max(0);
    let baseline = baseline.max(0);
    if counter < baseline {
        counter
    } else {
        counter - baseline
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageResult {
    pub ok: bool,
    pub charged: i64,
    pub balance: i64,
    pub bytes: i64,
    pub by_service: Vec<(i64, i64)>,
    pub skipped: usize,
}

/// A panel counter with the baseline that was saved when it was read.
#[derive(Debug, Clone, Copy)]
pub struct UsageReading {
    pub counter: i64,
    pub baseline: i64,
}

fn in_list(ids: &BTreeSet<i64>) -> (String, Vec<SqlValue>) {
    (
        placeholders(ids.len()),
        ids.iter().map(|id| SqlValue::from(*id)).collect(),
    )
}

pub async fn list_services(
    db: &Db,
    panel_code: Option<i64>,
    sale_only: bool,
) -> DbResult<Vec<BotResellerService>> {
    let mut filters = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if let Some(code) = panel_code {
        filters.push("panel_code = ?");
        binds.push(code.into());
    }
    if sale_only {
        filters.push("sale_enabled = ?");
        binds.push(true.into());
    }
    let mut tail = String::new();
    if !filters.is_empty() {
        tail = format!("WHERE {} ", filters.join(" AND "));
    }
    tail.push_str("ORDER BY id");
    let mut conn = db.pool().acquire().await?;
    fetch_models::<BotResellerService>(db, &mut conn, &tail, binds).await
}

pub async fn has_sale_services(db: &Db) -> DbResult<bool> {
    let row = sqlx::query(&db.sql("SELECT id FROM bot_reseller_services WHERE sale_enabled = ? LIMIT ?"))
        .bind(true)
        .bind(1i64)
        .fetch_optional(db.pool())
        .await?;
    Ok(row.is_some())
}

async fn get_by_id<M: Model>(db: &Db, id: i64) -> DbResult<Option<M>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<M>(db, &mut conn, "WHERE id = ?", vec![id.into()]).await
}

pub async fn get_service(db: &Db, service_id: i64) -> DbResult<Option<BotResellerService>> {
    get_by_id(db, service_id).await
}

pub async fn get_services(db: &Db, ids: &[i64]) -> DbResult<HashMap<i64, BotResellerService>> {
    let ids: BTreeSet<i64> = ids.iter().copied().collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let (marks, binds) = in_list(&ids);
    let mut conn = db.pool().acquire().await?;
    let rows =
        fetch_models::<BotResellerService>(db, &mut conn, &format!("WHERE id IN ({marks})"), binds).await?;
    Ok(rows.into_iter().map(|row| (row.id, row)).collect())
}

pub async fn save_service(
    db: &Db,
    service_id: Option<i64>,
    group_ids: &[i64],
    values: Vec<(&str, SqlValue)>,
) -> Option<BotResellerService> {
    let now = now_secs();
    let groups: BTreeSet<i64> = group_ids.iter().copied().collect();
    let group_json =
        pgb_core::encoding::py_json_dumps(&Value::Array(groups.into_iter().map(Value::from).collect()));
    let values: Vec<_> = values
        .into_iter()
        .filter(|(key, _)| BotResellerService::column_kind(key).is_some())
        .collect();
    let service_id = service_id.filter(|id| *id != 0);
    let result: DbResult<Option<BotResellerService>> = async {
        let mut tx = db.pool().begin().await?;
        let id = match service_id {
            Some(id) => {
                if fetch_model::<BotResellerService>(db, &mut tx, "WHERE id = ?", vec![id.into()])
                    .await?
                    .is_none()
                {
                    return Ok(None);
                }
                let mut set = values;
                set.retain(|(key, _)| *key != "group_ids" && *key != "updated_at");
                set.push(("group_ids", group_json.clone().into()));
                set.push(("updated_at", now.into()));
                db::update::<BotResellerService>(db, &mut tx, set, "WHERE id = ?", vec![id.into()]).await?;
                id
            }
            None => {
                let mut row: Vec<(&str, SqlValue)> = vec![
                    ("created_at", now.into()),
                    ("description", SqlValue::null_text()),
                    ("price_per_gb", 0i64.into()),
                    ("sale_enabled", true.into()),
                    ("max_users", 0i64.into()),
                    ("max_user_gb", 0.0.into()),
                    ("max_user_days", 0i64.into()),
                ];
                for (key, value) in values {
                    row.retain(|(existing, _)| *existing != key);
                    row.push((key, value));
                }
                row.retain(|(key, _)| *key != "group_ids" && *key != "updated_at");
                row.push(("group_ids", group_json.clone().into()));
                row.push(("updated_at", now.into()));
                db::insert::<BotResellerService>(db, &mut tx, row)
                    .await?
                    .ok_or(sqlx::Error::RowNotFound)?
            }
        };
        let saved = fetch_model::<BotResellerService>(db, &mut tx, "WHERE id = ?", vec![id.into()]).await?;
        tx.commit().await?;
        Ok(saved)
    }
    .await;
    match result {
        Ok(saved) => saved,
        Err(err) => {
            tracing::error!(
                "bot reseller service save failed id={}: {err}",
                py_opt(service_id)
            );
            None
        }
    }
}

fn py_opt(value: Option<i64>) -> String {
    value.map_or_else(|| "None".to_string(), |v| v.to_string())
}

pub async fn set_service_sale(db: &Db, service_id: i64, enabled: bool) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let matched = db::update::<BotResellerService>(
            db,
            &mut tx,
            vec![
                ("sale_enabled", enabled.into()),
                ("updated_at", now_secs().into()),
            ],
            "WHERE id = ?",
            vec![service_id.into()],
        )
        .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(matched > 0)
    };
    match result.await {
        Ok(done) => done,
        Err(err) => {
            tracing::error!("bot reseller service toggle failed id={service_id}: {err}");
            false
        }
    }
}

pub async fn get_reseller(db: &Db, reseller_id: i64) -> DbResult<Option<BotReseller>> {
    get_by_id(db, reseller_id).await
}

pub async fn get_reseller_by_user(db: &Db, telegram_id: i64) -> DbResult<Option<BotReseller>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<BotReseller>(db, &mut conn, "WHERE telegram_id = ?", vec![telegram_id.into()]).await
}

pub async fn ensure_reseller(db: &Db, telegram_id: i64) -> DbResult<Option<BotReseller>> {
    if let Some(existing) = get_reseller_by_user(db, telegram_id).await? {
        return Ok(Some(existing));
    }
    let result: DbResult<BotReseller> = async {
        let mut tx = db.pool().begin().await?;
        let id = db::insert::<BotReseller>(
            db,
            &mut tx,
            vec![
                ("telegram_id", telegram_id.into()),
                ("status", RESELLER_ACTIVE.into()),
                ("username_prefix", "".into()),
                ("username_suffix", "".into()),
                ("carry", 0.0.into()),
                ("renew_alerts", true.into()),
                ("created_at", now_secs().into()),
            ],
        )
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
        db::update::<BotReseller>(
            db,
            &mut tx,
            vec![("username_prefix", format!("rb{id}").into())],
            "WHERE id = ?",
            vec![id.into()],
        )
        .await?;
        let row = fetch_model::<BotReseller>(db, &mut tx, "WHERE id = ?", vec![id.into()])
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        tx.commit().await?;
        Ok(row)
    }
    .await;
    match result {
        Ok(row) => Ok(Some(row)),
        Err(err) if is_integrity_error(&err) => get_reseller_by_user(db, telegram_id).await,
        Err(err) => {
            tracing::error!("bot reseller create failed user={telegram_id}: {err}");
            Ok(None)
        }
    }
}

async fn update_by_id<M: Model>(db: &Db, id: i64, values: Vec<(&str, SqlValue)>) -> DbResult<()> {
    let mut tx = db.pool().begin().await?;
    db::update::<M>(db, &mut tx, values, "WHERE id = ?", vec![id.into()]).await?;
    tx.commit().await
}

pub async fn update_reseller(db: &Db, reseller_id: i64, values: Vec<(&str, SqlValue)>) -> bool {
    match update_by_id::<BotReseller>(db, reseller_id, values).await {
        Ok(()) => true,
        Err(err) => {
            tracing::error!("bot reseller update failed id={reseller_id}: {err}");
            false
        }
    }
}

pub async fn list_resellers(db: &Db, ids: Option<&[i64]>) -> DbResult<Vec<BotReseller>> {
    let mut conn = db.pool().acquire().await?;
    match ids {
        None => fetch_models::<BotReseller>(db, &mut conn, "ORDER BY id DESC", vec![]).await,
        Some(ids) => {
            let ids: BTreeSet<i64> = ids.iter().copied().collect();
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let (marks, binds) = in_list(&ids);
            fetch_models::<BotReseller>(
                db,
                &mut conn,
                &format!("WHERE id IN ({marks}) ORDER BY id DESC"),
                binds,
            )
            .await
        }
    }
}

pub async fn balances(db: &Db, telegram_ids: &[i64]) -> DbResult<HashMap<i64, i64>> {
    let ids: BTreeSet<i64> = telegram_ids.iter().copied().collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let (marks, binds) = in_list(&ids);
    let sql = format!(
        "SELECT id, amount FROM {} WHERE id IN ({marks})",
        quote(db.dialect(), User::TABLE)
    );
    let rows = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await?;
    rows.iter()
        .map(|row| Ok((db::get_i64(row, "id")?, get_opt_i64(row, "amount")?.unwrap_or(0))))
        .collect()
}

pub async fn get_grant(db: &Db, grant_id: i64) -> DbResult<Option<BotResellerGrant>> {
    get_by_id(db, grant_id).await
}

pub async fn has_approved_grant(db: &Db, telegram_id: i64) -> DbResult<bool> {
    let sql = "SELECT bot_reseller_grants.id FROM bot_reseller_grants \
               JOIN bot_resellers ON bot_resellers.id = bot_reseller_grants.reseller_id \
               WHERE bot_resellers.telegram_id = ? AND bot_reseller_grants.status = ? LIMIT ?";
    let row = sqlx::query(&db.sql(sql))
        .bind(telegram_id)
        .bind(GRANT_APPROVED)
        .bind(1i64)
        .fetch_optional(db.pool())
        .await?;
    Ok(row.is_some())
}

pub async fn list_grants(
    db: &Db,
    reseller_id: Option<i64>,
    status: Option<&str>,
    statuses: Option<&[&str]>,
) -> DbResult<Vec<BotResellerGrant>> {
    let mut filters = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if let Some(id) = reseller_id {
        filters.push("reseller_id = ?".to_string());
        binds.push(id.into());
    }
    if let Some(status) = status.filter(|s| !s.is_empty()) {
        filters.push("status = ?".to_string());
        binds.push(status.into());
    }
    if let Some(statuses) = statuses {
        if statuses.is_empty() {
            return Ok(Vec::new());
        }
        filters.push(format!("status IN ({})", placeholders(statuses.len())));
        binds.extend(statuses.iter().map(|s| SqlValue::from(*s)));
    }
    let mut tail = String::new();
    if !filters.is_empty() {
        tail = format!("WHERE {} ", filters.join(" AND "));
    }
    tail.push_str("ORDER BY requested_at DESC");
    let mut conn = db.pool().acquire().await?;
    fetch_models::<BotResellerGrant>(db, &mut conn, &tail, binds).await
}

pub async fn count_grants(db: &Db, status: &str) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(
        db,
        &mut conn,
        "SELECT COUNT(*) FROM bot_reseller_grants WHERE status = ?",
        vec![status.into()],
    )
    .await?
    .unwrap_or(0))
}

pub async fn request_grant(
    db: &Db,
    reseller_id: i64,
    service_id: i64,
) -> (Option<BotResellerGrant>, Option<String>) {
    let result: DbResult<(Option<BotResellerGrant>, Option<String>)> = async {
        let mut tx = db.pool().begin().await?;
        let existing = fetch_model::<BotResellerGrant>(
            db,
            &mut tx,
            "WHERE reseller_id = ? AND service_id = ?",
            vec![reseller_id.into(), service_id.into()],
        )
        .await?;
        if let Some(row) = &existing
            && (row.status == GRANT_PENDING || row.status == GRANT_APPROVED)
        {
            let status = row.status.clone();
            return Ok((existing, Some(status)));
        }
        let now = now_secs();
        let id = match existing {
            Some(row) => {
                db::update::<BotResellerGrant>(
                    db,
                    &mut tx,
                    vec![
                        ("status", GRANT_PENDING.into()),
                        ("reject_reason", SqlValue::null_text()),
                        ("requested_at", now.into()),
                        ("decided_at", SqlValue::null_int()),
                        ("decided_by", SqlValue::null_int()),
                    ],
                    "WHERE id = ?",
                    vec![row.id.into()],
                )
                .await?;
                row.id
            }
            None => db::insert::<BotResellerGrant>(
                db,
                &mut tx,
                vec![
                    ("reseller_id", reseller_id.into()),
                    ("service_id", service_id.into()),
                    ("status", GRANT_PENDING.into()),
                    ("reject_reason", SqlValue::null_text()),
                    ("requested_at", now.into()),
                    ("decided_at", SqlValue::null_int()),
                    ("decided_by", SqlValue::null_int()),
                ],
            )
            .await?
            .ok_or(sqlx::Error::RowNotFound)?,
        };
        let row = fetch_model::<BotResellerGrant>(db, &mut tx, "WHERE id = ?", vec![id.into()]).await?;
        tx.commit().await?;
        Ok((row, None))
    }
    .await;
    match result {
        Ok(outcome) => outcome,
        Err(err) => {
            tracing::error!(
                "bot reseller grant request failed reseller={reseller_id} service={service_id}: {err}"
            );
            (None, Some("error".into()))
        }
    }
}

pub async fn decide_grant(
    db: &Db,
    grant_id: i64,
    status: &str,
    actor_id: Option<i64>,
    values: Vec<(&str, SqlValue)>,
) -> anyhow::Result<Option<BotResellerGrant>> {
    if ![GRANT_APPROVED, GRANT_REJECTED, GRANT_REVOKED].contains(&status) {
        anyhow::bail!("{status}");
    }
    let result: DbResult<Option<BotResellerGrant>> = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<BotResellerGrant>(db, &mut tx, "WHERE id = ?", vec![grant_id.into()])
            .await?
            .is_none()
        {
            return Ok(None);
        }
        let mut set: Vec<(&str, SqlValue)> = vec![
            ("status", status.into()),
            ("decided_at", now_secs().into()),
            ("decided_by", actor_id.into()),
        ];
        for (key, value) in values {
            if BotResellerGrant::column_kind(key).is_none() {
                continue;
            }
            set.retain(|(existing, _)| *existing != key);
            set.push((key, value));
        }
        db::update::<BotResellerGrant>(db, &mut tx, set, "WHERE id = ?", vec![grant_id.into()]).await?;
        let row = fetch_model::<BotResellerGrant>(db, &mut tx, "WHERE id = ?", vec![grant_id.into()]).await?;
        tx.commit().await?;
        Ok(row)
    }
    .await;
    match result {
        Ok(row) => Ok(row),
        Err(err) => {
            tracing::error!("bot reseller grant decide failed id={grant_id}: {err}");
            Ok(None)
        }
    }
}

pub async fn update_grant(db: &Db, grant_id: i64, values: Vec<(&str, SqlValue)>) -> bool {
    match update_by_id::<BotResellerGrant>(db, grant_id, values).await {
        Ok(()) => true,
        Err(err) => {
            tracing::error!("bot reseller grant update failed id={grant_id}: {err}");
            false
        }
    }
}

pub async fn add_user(db: &Db, values: Vec<(&str, SqlValue)>) -> Option<BotResellerUser> {
    let mut row: Vec<(&str, SqlValue)> =
        vec![("created_at", now_secs().into()), ("baseline_bytes", 0i64.into())];
    for (key, value) in values {
        row.retain(|(existing, _)| *existing != key);
        row.push((key, value));
    }
    let find = |name: &str| {
        row.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    };
    let panel_key = find("panel_code").zip(find("panel_user_id"));
    let result: DbResult<Option<BotResellerUser>> = async {
        let mut tx = db.pool().begin().await?;
        // SQLite panels reuse freed ids, so a deleted row can still hold this one.
        if let Some((panel_code, panel_user_id)) = panel_key {
            let sql = format!(
                "UPDATE {} SET panel_user_id = -id \
                 WHERE panel_code = ? AND panel_user_id = ? AND deleted_at IS NOT NULL",
                quote(db.dialect(), BotResellerUser::TABLE)
            );
            let sql = db.sql(&sql);
            db::bind_all(sqlx::query(&sql), vec![panel_code, panel_user_id])
                .execute(&mut *tx)
                .await?;
        }
        let id = db::insert::<BotResellerUser>(db, &mut tx, row)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        let user = fetch_model::<BotResellerUser>(db, &mut tx, "WHERE id = ?", vec![id.into()]).await?;
        tx.commit().await?;
        Ok(user)
    }
    .await;
    match result {
        Ok(user) => user,
        Err(err) => {
            tracing::error!("bot reseller user insert failed: {err}");
            None
        }
    }
}

pub async fn get_user(db: &Db, user_row_id: i64) -> DbResult<Option<BotResellerUser>> {
    get_by_id(db, user_row_id).await
}

pub async fn list_users(
    db: &Db,
    reseller_id: i64,
    service_id: Option<i64>,
) -> DbResult<Vec<BotResellerUser>> {
    let mut tail = "WHERE reseller_id = ? AND deleted_at IS NULL".to_string();
    let mut binds: Vec<SqlValue> = vec![reseller_id.into()];
    if let Some(service_id) = service_id {
        tail.push_str(" AND service_id = ?");
        binds.push(service_id.into());
    }
    tail.push_str(" ORDER BY id DESC");
    let mut conn = db.pool().acquire().await?;
    fetch_models::<BotResellerUser>(db, &mut conn, &tail, binds).await
}

pub async fn live_users(db: &Db) -> DbResult<Vec<BotResellerUser>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<BotResellerUser>(db, &mut conn, "WHERE deleted_at IS NULL", vec![]).await
}

async fn grouped_counts(db: &Db, sql: &str, binds: Vec<SqlValue>) -> DbResult<HashMap<i64, i64>> {
    let rows = db::bind_all(sqlx::query(&db.sql(sql)), binds)
        .fetch_all(db.pool())
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                get_opt_i64_at(row, 0)?.unwrap_or(0),
                get_opt_i64_at(row, 1)?.unwrap_or(0),
            ))
        })
        .collect()
}

pub async fn count_users(db: &Db, reseller_id: i64) -> DbResult<HashMap<i64, i64>> {
    grouped_counts(
        db,
        "SELECT service_id, COUNT(*) FROM bot_reseller_users \
         WHERE reseller_id = ? AND deleted_at IS NULL GROUP BY service_id",
        vec![reseller_id.into()],
    )
    .await
}

pub async fn count_all_users(db: &Db) -> DbResult<HashMap<i64, i64>> {
    grouped_counts(
        db,
        "SELECT reseller_id, COUNT(*) FROM bot_reseller_users \
         WHERE deleted_at IS NULL GROUP BY reseller_id",
        vec![],
    )
    .await
}

pub async fn update_user(db: &Db, user_row_id: i64, values: Vec<(&str, SqlValue)>) -> bool {
    match update_by_id::<BotResellerUser>(db, user_row_id, values).await {
        Ok(()) => true,
        Err(err) => {
            tracing::error!("bot reseller user update failed id={user_row_id}: {err}");
            false
        }
    }
}

pub async fn set_renew_alerted(db: &Db, user_row_ids: &[i64], mark: Option<&str>) -> DbResult<()> {
    set_on_users(db, user_row_ids, "renew_alerted", mark).await
}

pub async fn set_disabled_by(db: &Db, user_row_ids: &[i64], value: Option<&str>) -> DbResult<()> {
    set_on_users(db, user_row_ids, "disabled_by", value).await
}

async fn set_on_users(db: &Db, user_row_ids: &[i64], column: &str, value: Option<&str>) -> DbResult<()> {
    if user_row_ids.is_empty() {
        return Ok(());
    }
    let tail = format!("WHERE id IN ({})", placeholders(user_row_ids.len()));
    let binds = user_row_ids.iter().map(|id| SqlValue::from(*id)).collect();
    let mut tx = db.pool().begin().await?;
    db::update::<BotResellerUser>(db, &mut tx, vec![(column, value.into())], &tail, binds).await?;
    tx.commit().await
}

pub async fn apply_usage(
    db: &Db,
    reseller_id: i64,
    readings: &HashMap<i64, UsageReading>,
    prices: &HashMap<i64, f64>,
    now: Option<i64>,
) -> UsageResult {
    let now = now.filter(|n| *n != 0).unwrap_or_else(now_secs);
    if readings.is_empty() {
        return UsageResult {
            ok: true,
            ..UsageResult::default()
        };
    }
    let failed = UsageResult::default();
    let result: DbResult<UsageResult> = async {
        let lock = for_update(db.dialect());
        let mut tx = db.pool().begin().await?;
        let Some(reseller) = fetch_model::<BotReseller>(
            db,
            &mut tx,
            &format!("WHERE id = ?{lock}"),
            vec![reseller_id.into()],
        )
        .await?
        else {
            return Ok(UsageResult::default());
        };
        let Some(wallet_amount) = wallet_ledger::lock_balance(db, &mut tx, reseller.telegram_id).await?
        else {
            return Ok(UsageResult::default());
        };

        let ids: Vec<i64> = readings.keys().copied().collect();
        let mut binds: Vec<SqlValue> = vec![reseller.id.into()];
        binds.extend(ids.iter().map(|id| SqlValue::from(*id)));
        let users = fetch_models::<BotResellerUser>(
            db,
            &mut tx,
            &format!(
                "WHERE reseller_id = ? AND deleted_at IS NULL AND id IN ({}){lock}",
                placeholders(ids.len())
            ),
            binds,
        )
        .await?;

        let mut exact_by_service: Vec<(i64, f64)> = Vec::new();
        let mut bytes_by_service: Vec<(i64, i64)> = Vec::new();
        let mut skipped = readings.len() - users.len();
        for user in &users {
            let UsageReading { counter, baseline } = readings[&user.id];
            if user.baseline_bytes != baseline {
                skipped += 1;
                continue;
            }
            let delta = usage_delta(counter, user.baseline_bytes);
            db::update::<BotResellerUser>(
                db,
                &mut tx,
                vec![("baseline_bytes", counter.into())],
                "WHERE id = ?",
                vec![user.id.into()],
            )
            .await?;
            if delta <= 0 {
                continue;
            }
            let price = prices
                .get(&user.service_id)
                .copied()
                .filter(|p| *p != 0.0)
                .unwrap_or(0.0);
            let cost = delta as f64 / GB as f64 * price;
            match exact_by_service.iter_mut().find(|(id, _)| *id == user.service_id) {
                Some(entry) => entry.1 += cost,
                None => exact_by_service.push((user.service_id, cost)),
            }
            match bytes_by_service.iter_mut().find(|(id, _)| *id == user.service_id) {
                Some(entry) => entry.1 += delta,
                None => bytes_by_service.push((user.service_id, delta)),
            }
        }

        let mut exact = 0.0;
        for (_, amount) in &exact_by_service {
            exact += amount;
        }
        exact += reseller.carry;
        let charge = exact.trunc() as i64;
        let carry = round6(exact - charge as f64);
        let balance = wallet_amount - charge;
        db::update::<BotReseller>(
            db,
            &mut tx,
            vec![("carry", carry.into())],
            "WHERE id = ?",
            vec![reseller.id.into()],
        )
        .await?;
        wallet_ledger::set_balance(
            db,
            &mut tx,
            reseller.telegram_id,
            wallet_amount,
            balance,
            &Change::new(Reason::ResellerBilling).about("bot_reseller", reseller.id),
        )
        .await?;

        let hour = hour_of(now);
        for (service_id, used) in &bytes_by_service {
            let service_exact = exact_by_service
                .iter()
                .find(|(id, _)| id == service_id)
                .map_or(0.0, |(_, amount)| *amount);
            let row = fetch_model::<BotResellerUsageHourly>(
                db,
                &mut tx,
                "WHERE reseller_id = ? AND service_id = ? AND hour = ?",
                vec![reseller.id.into(), (*service_id).into(), hour.into()],
            )
            .await?;
            match row {
                None => {
                    db::insert::<BotResellerUsageHourly>(
                        db,
                        &mut tx,
                        vec![
                            ("reseller_id", reseller.id.into()),
                            ("service_id", (*service_id).into()),
                            ("hour", hour.into()),
                            ("bytes", (*used).into()),
                            ("amount", round6(service_exact).into()),
                        ],
                    )
                    .await?;
                }
                Some(row) => {
                    db::update::<BotResellerUsageHourly>(
                        db,
                        &mut tx,
                        vec![
                            ("bytes", (row.bytes + used).into()),
                            ("amount", round6(row.amount + service_exact).into()),
                        ],
                        "WHERE id = ?",
                        vec![row.id.into()],
                    )
                    .await?;
                }
            }
        }
        tx.commit().await?;
        Ok(UsageResult {
            ok: true,
            charged: charge,
            balance,
            bytes: bytes_by_service.iter().map(|(_, used)| used).sum(),
            by_service: bytes_by_service,
            skipped,
        })
    }
    .await;
    match result {
        Ok(outcome) => outcome,
        Err(err) => {
            tracing::error!("bot reseller usage charge failed reseller={reseller_id}: {err}");
            failed
        }
    }
}

pub async fn usage_rows(
    db: &Db,
    reseller_id: i64,
    since: i64,
    service_id: Option<i64>,
) -> DbResult<Vec<BotResellerUsageHourly>> {
    let mut tail = "WHERE reseller_id = ? AND hour >= ?".to_string();
    let mut binds: Vec<SqlValue> = vec![reseller_id.into(), since.into()];
    if let Some(service_id) = service_id {
        tail.push_str(" AND service_id = ?");
        binds.push(service_id.into());
    }
    tail.push_str(" ORDER BY hour DESC");
    let mut conn = db.pool().acquire().await?;
    fetch_models::<BotResellerUsageHourly>(db, &mut conn, &tail, binds).await
}

pub async fn usage_totals(
    db: &Db,
    since: i64,
    reseller_id: Option<i64>,
) -> DbResult<HashMap<i64, (i64, f64)>> {
    let dialect = db.dialect();
    let mut sql = format!(
        "SELECT reseller_id, {}, {} FROM bot_reseller_usage_hourly WHERE hour >= ?",
        int_aggregate(dialect, "SUM(bytes)"),
        float_aggregate(dialect, "SUM(amount)")
    );
    let mut binds: Vec<SqlValue> = vec![since.into()];
    if let Some(id) = reseller_id {
        sql.push_str(" AND reseller_id = ?");
        binds.push(id.into());
    }
    sql.push_str(" GROUP BY reseller_id");
    let rows = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                get_opt_i64_at(row, 0)?.unwrap_or(0),
                (
                    get_opt_i64_at(row, 1)?.unwrap_or(0),
                    get_opt_f64_at(row, 2)?.unwrap_or(0.0),
                ),
            ))
        })
        .collect()
}
