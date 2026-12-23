use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use pgb_core::Db;

use crate::db::{
    self, DbResult, Model, SqlValue, fetch_model, fetch_models, get_opt_i64, get_opt_i64_at, get_opt_string,
    int_aggregate, placeholders, quote,
};
use crate::format::ascii_digit;
use crate::models::User;
use crate::models::consts::user_status::{AUTO_CLEAR, LEGACY, PERSISTENT};
use crate::repo::wallet_ledger::{self, Change};

pub const BULK_ID_CHUNK_SIZE: usize = 1000;

const STATUS_CACHE_TTL: Duration = Duration::from_secs(30);
const SESSION_VERSION_CACHE_TTL: Duration = Duration::from_secs(30);
const STATUS_CACHE_MAX: usize = 20_000;

type Cache<V> = Mutex<HashMap<i64, (Instant, V)>>;

fn status_cache() -> &'static Cache<Option<String>> {
    static CACHE: OnceLock<Cache<Option<String>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn session_version_cache() -> &'static Cache<i64> {
    static CACHE: OnceLock<Cache<i64>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub fn invalidate_user_status_cache(user_id: i64) {
    if let Ok(mut cache) = status_cache().lock() {
        cache.remove(&user_id);
    }
}

fn invalidate_session_version(user_id: i64) {
    if let Ok(mut cache) = session_version_cache().lock() {
        cache.remove(&user_id);
    }
}

fn set_status_local(user_id: i64, value: Option<String>) {
    let Ok(mut cache) = status_cache().lock() else {
        return;
    };
    cache.insert(user_id, (Instant::now(), value));
    if cache.len() > STATUS_CACHE_MAX {
        cache.retain(|_, (at, _)| at.elapsed() <= STATUS_CACHE_TTL);
    }
}

fn user_table(db: &Db) -> String {
    quote(db.dialect(), User::TABLE)
}

fn clean_user_ids(user_ids: &[i64]) -> Vec<i64> {
    let mut seen = std::collections::HashSet::new();
    user_ids
        .iter()
        .copied()
        .filter(|id| *id != 0 && seen.insert(*id))
        .collect()
}

fn insert_defaults() -> Vec<(&'static str, SqlValue)> {
    vec![
        ("amount", SqlValue::from(0i64)),
        ("invite", SqlValue::from(0i64)),
        ("tested", SqlValue::from(false)),
    ]
}

fn with_defaults(values: Vec<(&'static str, SqlValue)>) -> Vec<(&'static str, SqlValue)> {
    let mut out = values;
    for (name, value) in insert_defaults() {
        if !out.iter().any(|(existing, _)| *existing == name) {
            out.push((name, value));
        }
    }
    out
}

async fn upsert_status(
    db: &Db,
    user_id: i64,
    status: Option<&str>,
    time_s: Option<i64>,
    language: Option<&str>,
) -> DbResult<()> {
    let mut tx = db.pool().begin().await?;
    let mut set = vec![("status", SqlValue::from(status))];
    if let Some(language) = language {
        set.push(("language", SqlValue::from(language)));
    }
    let matched = db::update::<User>(db, &mut tx, set, "WHERE id = ?", vec![user_id.into()]).await?;
    if matched == 0 {
        let values = with_defaults(vec![
            ("id", user_id.into()),
            ("status", status.into()),
            ("time_s", time_s.into()),
            ("language", language.unwrap_or("fa").into()),
        ]);
        db::insert::<User>(db, &mut tx, values).await?;
    }
    tx.commit().await?;
    invalidate_user_status_cache(user_id);
    Ok(())
}

pub async fn set_user_status(
    db: &Db,
    user_id: i64,
    status: &str,
    time_s: Option<i64>,
    language: Option<&str>,
) -> DbResult<()> {
    upsert_status(db, user_id, Some(status), time_s, language).await
}

pub async fn clear_user_status(
    db: &Db,
    user_id: i64,
    time_s: Option<i64>,
    language: Option<&str>,
) -> DbResult<()> {
    upsert_status(db, user_id, None, time_s, language).await
}

pub async fn set_user_language(db: &Db, user_id: i64, language: &str) -> DbResult<()> {
    let mut conn = db.pool().acquire().await?;
    db::update::<User>(
        db,
        &mut conn,
        vec![("language", language.into())],
        "WHERE id = ?",
        vec![user_id.into()],
    )
    .await?;
    Ok(())
}

async fn read_db_status(db: &Db, user_id: i64) -> DbResult<Option<String>> {
    let sql = format!("SELECT status FROM {} WHERE id = ?", user_table(db));
    let row = sqlx::query(&db.sql(&sql))
        .bind(user_id)
        .fetch_optional(db.pool())
        .await?;
    let raw = match row {
        Some(row) => get_opt_string(&row, "status")?,
        None => None,
    };
    Ok(raw.filter(|value| !LEGACY.contains(&value.as_str())))
}

pub async fn get_user_status(db: &Db, user_id: i64) -> DbResult<Option<String>> {
    if let Ok(mut cache) = status_cache().lock() {
        match cache.get(&user_id) {
            Some((at, value)) if at.elapsed() <= STATUS_CACHE_TTL => return Ok(value.clone()),
            Some(_) => {
                cache.remove(&user_id);
            }
            None => {}
        }
    }
    let status = read_db_status(db, user_id).await?;
    set_status_local(user_id, status.clone());
    Ok(status)
}

pub async fn clear_reactivatable_status(db: &Db, user_id: i64) -> DbResult<Option<String>> {
    let mut tx = db.pool().begin().await?;
    let sql = format!("SELECT status FROM {} WHERE id = ?", user_table(db));
    let row = sqlx::query(&db.sql(&sql))
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
    let previous = match row {
        Some(row) => get_opt_string(&row, "status")?,
        None => None,
    };
    let Some(previous) = previous.filter(|value| AUTO_CLEAR.contains(&value.as_str())) else {
        return Ok(None);
    };
    db::update::<User>(
        db,
        &mut tx,
        vec![("status", SqlValue::null_text())],
        "WHERE id = ?",
        vec![user_id.into()],
    )
    .await?;
    tx.commit().await?;
    invalidate_user_status_cache(user_id);
    Ok(Some(previous))
}

pub async fn read_user(db: &Db, user_id: i64) -> DbResult<Option<User>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<User>(db, &mut conn, "WHERE id = ?", vec![user_id.into()]).await
}

pub async fn update_user(db: &Db, user_id: i64, values: Vec<(&str, SqlValue)>) -> DbResult<bool> {
    let mut language = None;
    let mut rest = Vec::new();
    for (key, value) in values {
        match key {
            "language" => language = Some(value),
            "step" => {}
            _ => rest.push((key, value)),
        }
    }
    let language = language.filter(|value| !matches!(value, SqlValue::Text(None)));
    if let Some(SqlValue::Text(Some(language))) = &language {
        set_user_language(db, user_id, language).await?;
    }
    if rest.is_empty() {
        return Ok(language.is_some());
    }
    let mut tx = db.pool().begin().await?;
    let exists = sqlx::query(&db.sql(&format!("SELECT id FROM {} WHERE id = ?", user_table(db))))
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        .is_some();
    if !exists {
        return Ok(false);
    }
    let set: Vec<_> = rest
        .into_iter()
        .filter(|(key, _)| User::column_kind(key).is_some())
        .collect();
    db::update::<User>(db, &mut tx, set, "WHERE id = ?", vec![user_id.into()]).await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn claim_trial(db: &Db, user_id: i64) -> DbResult<bool> {
    set_trial(db, user_id, true, " AND (tested IS NULL OR NOT tested)").await
}

pub async fn release_trial(db: &Db, user_id: i64) -> DbResult<bool> {
    set_trial(db, user_id, false, " AND tested").await
}

async fn set_trial(db: &Db, user_id: i64, tested: bool, condition: &str) -> DbResult<bool> {
    let mut tx = db.pool().begin().await?;
    let updated = db::update::<User>(
        db,
        &mut tx,
        vec![("tested", tested.into())],
        &format!("WHERE id = ?{condition}"),
        vec![user_id.into()],
    )
    .await?;
    tx.commit().await?;
    Ok(updated > 0)
}

pub async fn increment_invites(db: &Db, user_id: i64) -> DbResult<(bool, &'static str)> {
    let sql = format!(
        "UPDATE {} SET invite = (COALESCE(invite, 0) + 1) WHERE id = ?",
        user_table(db)
    );
    let matched = sqlx::query(&db.sql(&sql))
        .bind(user_id)
        .execute(db.pool())
        .await?
        .rows_affected();
    if matched > 0 {
        Ok((true, "The number of invitations has been successfully increased."))
    } else {
        Ok((false, "There is no user....."))
    }
}

pub async fn update_ref(db: &Db, user_id: i64, ref_value: i64) -> DbResult<(bool, &'static str)> {
    let Some(user) = read_user(db, user_id).await? else {
        return Ok((false, "There is no user."));
    };
    if user.r#ref.is_some_and(|value| value != 0) {
        return Ok((false, "The referral has already been registered."));
    }
    if read_user(db, ref_value).await?.is_none() {
        return Ok((false, "The referral user is not valid."));
    }
    if ref_value == user_id {
        return Ok((false, "You cannot register yourself as a referral."));
    }
    let mut conn = db.pool().acquire().await?;
    db::update::<User>(
        db,
        &mut conn,
        vec![("ref", ref_value.into())],
        "WHERE id = ?",
        vec![user_id.into()],
    )
    .await?;
    drop(conn);
    let (ok, message) = increment_invites(db, ref_value).await?;
    if ok {
        Ok((ok, message))
    } else {
        Ok((false, "Invite Ezafe Nashod"))
    }
}

pub async fn count_referred_users(db: &Db, referrer_id: i64) -> (i64, i64) {
    let sql = format!(
        "SELECT COUNT(*), {} FROM {} WHERE {} = ?",
        int_aggregate(db.dialect(), "SUM(CASE WHEN amount > 0 THEN 1 ELSE 0 END)"),
        user_table(db),
        quote(db.dialect(), "ref")
    );
    let result = async {
        let row = sqlx::query(&db.sql(&sql))
            .bind(referrer_id)
            .fetch_one(db.pool())
            .await?;
        DbResult::Ok((
            get_opt_i64_at(&row, 0)?.unwrap_or(0),
            get_opt_i64_at(&row, 1)?.unwrap_or(0),
        ))
    };
    match result.await {
        Ok(counts) => counts,
        Err(err) => {
            tracing::error!("Error counting referred users: {err}");
            (0, 0)
        }
    }
}

pub async fn get_users_with_tested(db: &Db) -> DbResult<Vec<User>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<User>(db, &mut conn, "WHERE tested = ?", vec![true.into()]).await
}

pub async fn release_trials(db: &Db, user_ids: &[i64]) -> DbResult<u64> {
    let ids = clean_user_ids(user_ids);
    let mut updated = 0;
    let mut tx = db.pool().begin().await?;
    for chunk in ids.chunks(BULK_ID_CHUNK_SIZE) {
        updated += db::update::<User>(
            db,
            &mut tx,
            vec![("tested", false.into())],
            &format!("WHERE id IN ({})", placeholders(chunk.len())),
            chunk.iter().map(|id| SqlValue::from(*id)).collect(),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(updated)
}

pub async fn count_all_users(db: &Db) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    let sql = format!("SELECT COUNT(*) FROM {}", user_table(db));
    Ok(db::fetch_int(db, &mut conn, &sql, vec![]).await?.unwrap_or(0))
}

fn persistent_list() -> String {
    PERSISTENT
        .iter()
        .map(|status| format!("'{status}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn active_status_expr(column: &str) -> String {
    format!("({column} IS NULL OR ({column} NOT IN ({})))", persistent_list())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct UserStats {
    pub total: i64,
    pub banned: i64,
    pub blocked: i64,
    pub deleted: i64,
    pub active: i64,
    pub members_month: i64,
    pub members_week: i64,
    pub members_day: i64,
    pub members_1d_ago: i64,
    pub members_2d_ago: i64,
    pub members_3d_ago: i64,
    pub members_today: i64,
}

#[allow(clippy::too_many_arguments)]
pub async fn get_user_stats(
    db: &Db,
    month_ts: i64,
    week_ts: i64,
    day_ts: i64,
    day_2_ts: Option<i64>,
    day_3_ts: Option<i64>,
    day_4_ts: Option<i64>,
    today_ts: Option<i64>,
) -> DbResult<UserStats> {
    let dialect = db.dialect();
    let sum = |cond: &str| int_aggregate(dialect, &format!("SUM(CASE WHEN {cond} THEN 1 ELSE 0 END)"));
    let mut cols = vec![
        "COUNT(*)".to_string(),
        sum("status = 'ban'"),
        sum("status = 'BlockedBot'"),
        sum("status = 'DeleteAccount'"),
        sum(&active_status_expr("status")),
        sum("time_s >= ?"),
        sum("time_s >= ?"),
        sum("time_s >= ?"),
    ];
    let mut binds: Vec<SqlValue> = vec![month_ts.into(), week_ts.into(), day_ts.into()];
    if let Some(today) = today_ts {
        cols.push(sum("time_s >= ?"));
        binds.push(today.into());
    }
    let days = match (day_2_ts, day_3_ts, day_4_ts) {
        (Some(d2), Some(d3), Some(d4)) => {
            for _ in 0..3 {
                cols.push(sum("(time_s >= ? AND time_s < ?)"));
            }
            binds.extend([d2, day_ts, d3, d2, d4, d3].map(SqlValue::from));
            true
        }
        _ => false,
    };
    let sql = format!("SELECT {} FROM {}", cols.join(", "), user_table(db));
    let row = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_one(db.pool())
        .await?;
    let at = |index| get_opt_i64_at(&row, index).map(|value| value.unwrap_or(0));
    let mut stats = UserStats {
        total: at(0)?,
        banned: at(1)?,
        blocked: at(2)?,
        deleted: at(3)?,
        active: at(4)?,
        members_month: at(5)?,
        members_week: at(6)?,
        members_day: at(7)?,
        ..UserStats::default()
    };
    let mut next = 8;
    if today_ts.is_some() {
        stats.members_today = at(next)?;
        next += 1;
    }
    if days {
        stats.members_1d_ago = at(next)?;
        stats.members_2d_ago = at(next + 1)?;
        stats.members_3d_ago = at(next + 2)?;
    }
    Ok(stats)
}

pub async fn add_money(db: &Db, user_id: i64, money: i64, change: &Change) -> DbResult<Option<i64>> {
    let mut tx = db.pool().begin().await?;
    let balance = wallet_ledger::shift(db, &mut tx, user_id, money, change).await?;
    tx.commit().await?;
    Ok(balance)
}

pub async fn count_users(db: &Db, user_ids: Option<&[i64]>) -> DbResult<i64> {
    let Some(user_ids) = user_ids else {
        return count_all_users(db).await;
    };
    let ids = clean_user_ids(user_ids);
    let mut total = 0;
    let mut conn = db.pool().acquire().await?;
    for chunk in ids.chunks(BULK_ID_CHUNK_SIZE) {
        let sql = format!(
            "SELECT COUNT(*) FROM {} WHERE id IN ({})",
            user_table(db),
            placeholders(chunk.len())
        );
        let binds = chunk.iter().map(|id| SqlValue::from(*id)).collect();
        total += db::fetch_int(db, &mut conn, &sql, binds).await?.unwrap_or(0);
    }
    Ok(total)
}

pub async fn add_balance_bulk(
    db: &Db,
    amount: i64,
    user_ids: Option<&[i64]>,
    change: &Change,
) -> DbResult<u64> {
    let base = format!("UPDATE {} SET amount = (COALESCE(amount, 0) + ?)", user_table(db));
    let ids = user_ids.map(clean_user_ids);
    let chunks: Vec<Option<&[i64]>> = match &ids {
        None => vec![None],
        Some(ids) => ids.chunks(BULK_ID_CHUNK_SIZE).map(Some).collect(),
    };
    if chunks.is_empty() {
        return Ok(0);
    }
    let mut updated = 0;
    let mut tx = db.pool().begin().await?;
    for chunk in chunks {
        let mut binds = vec![SqlValue::from(amount)];
        let mut sql = base.clone();
        if let Some(ids) = chunk {
            sql.push_str(&format!(" WHERE id IN ({})", placeholders(ids.len())));
            binds.extend(ids.iter().map(|id| SqlValue::from(*id)));
        }
        updated += db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        wallet_ledger::record_bulk(db, &mut tx, chunk, amount, change).await?;
    }
    tx.commit().await?;
    Ok(updated)
}

pub async fn count_since(db: &Db, timestamp: i64) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    let sql = format!("SELECT COUNT(*) FROM {} WHERE time_s >= ?", user_table(db));
    Ok(db::fetch_int(db, &mut conn, &sql, vec![timestamp.into()])
        .await?
        .unwrap_or(0))
}

pub fn phone_candidates(phone: &str) -> Vec<String> {
    let digits: String = phone
        .chars()
        .map(ascii_digit)
        .filter(char::is_ascii_digit)
        .collect();
    let digits = digits.strip_prefix("00").unwrap_or(&digits).to_string();
    if digits.is_empty() {
        return Vec::new();
    }
    let len = digits.chars().count();
    let mut candidates = vec![digits.clone()];
    if digits.starts_with("98") && len >= 12 {
        candidates.push(format!("0{}", &digits[2..]));
    } else if digits.starts_with('9') && len == 10 {
        candidates.push(format!("0{digits}"));
    }
    if digits.starts_with('0') && len >= 11 {
        candidates.push(format!("98{}", &digits[1..]));
    }
    if !digits.starts_with("98") && len >= 10 {
        candidates.push(format!("98{digits}"));
    }
    let plus: Vec<String> = candidates.iter().map(|c| format!("+{c}")).collect();
    candidates.extend(plus);
    let mut seen = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter(|c| !c.is_empty() && seen.insert(c.clone()))
        .collect()
}

pub async fn get_user_by_phone(db: &Db, phone: &str) -> DbResult<Option<User>> {
    let candidates = phone_candidates(phone);
    if candidates.is_empty() {
        return Ok(None);
    }
    let mut conn = db.pool().acquire().await?;
    for candidate in candidates {
        let user = fetch_model::<User>(db, &mut conn, "WHERE number = ?", vec![candidate.into()]).await?;
        if user.is_some() {
            return Ok(user);
        }
    }
    Ok(None)
}

pub async fn get_user_by_api_key_hash(db: &Db, api_key_hash: &str) -> DbResult<Option<User>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<User>(db, &mut conn, "WHERE api_key_hash = ?", vec![api_key_hash.into()]).await
}

pub async fn set_user_api_key(
    db: &Db,
    user_id: i64,
    api_key_hash: &str,
    api_key_encrypted: &str,
    created_at: i64,
) -> DbResult<()> {
    let mut conn = db.pool().acquire().await?;
    db::update::<User>(
        db,
        &mut conn,
        vec![
            ("api_key_hash", api_key_hash.into()),
            ("api_key_encrypted", api_key_encrypted.into()),
            ("api_key_created_at", created_at.into()),
        ],
        "WHERE id = ?",
        vec![user_id.into()],
    )
    .await?;
    Ok(())
}

pub async fn get_session_version(db: &Db, user_id: i64) -> DbResult<i64> {
    if let Ok(cache) = session_version_cache().lock()
        && let Some((at, version)) = cache.get(&user_id)
        && at.elapsed() <= SESSION_VERSION_CACHE_TTL
    {
        return Ok(*version);
    }
    let sql = format!("SELECT session_version FROM {} WHERE id = ?", user_table(db));
    let row = sqlx::query(&db.sql(&sql))
        .bind(user_id)
        .fetch_optional(db.pool())
        .await?;
    let version = match row {
        Some(row) => get_opt_i64(&row, "session_version").unwrap_or(None).unwrap_or(0),
        None => 0,
    };
    if let Ok(mut cache) = session_version_cache().lock() {
        cache.insert(user_id, (Instant::now(), version));
        if cache.len() > STATUS_CACHE_MAX {
            cache.retain(|_, (at, _)| at.elapsed() <= SESSION_VERSION_CACHE_TTL);
        }
    }
    Ok(version)
}

pub async fn bump_session_version(db: &Db, user_id: i64) -> DbResult<bool> {
    let sql = format!(
        "UPDATE {} SET session_version = (COALESCE(session_version, 0) + 1) WHERE id = ?",
        user_table(db)
    );
    let matched = sqlx::query(&db.sql(&sql))
        .bind(user_id)
        .execute(db.pool())
        .await?
        .rows_affected();
    if matched > 0 {
        invalidate_session_version(user_id);
    }
    Ok(matched > 0)
}

pub async fn get_user_by_id(db: &Db, user_id: i64) -> DbResult<Option<User>> {
    read_user(db, user_id).await
}

/// `language` is for a new row only: a known user keeps the one they chose.
pub async fn add_user(
    db: &Db,
    user_id: i64,
    step: &str,
    time_s: Option<i64>,
    language: Option<&str>,
) -> DbResult<()> {
    let db_status = PERSISTENT.contains(&step).then_some(step);
    let mut values = Vec::new();
    if let Some(status) = db_status {
        values.push(("status", SqlValue::from(status)));
    }
    let mut tx = db.pool().begin().await?;
    if !values.is_empty() {
        let matched = db::update::<User>(db, &mut tx, values, "WHERE id = ?", vec![user_id.into()]).await?;
        if matched > 0 {
            tx.commit().await?;
            invalidate_user_status_cache(user_id);
            return Ok(());
        }
    } else {
        let sql = format!("SELECT id FROM {} WHERE id = ?", user_table(db));
        let exists = sqlx::query(&db.sql(&sql))
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?;
        if exists.is_some() {
            return Ok(());
        }
    }
    let values = with_defaults(vec![
        ("id", user_id.into()),
        ("status", db_status.into()),
        ("time_s", time_s.into()),
        ("amount", 0i64.into()),
        ("language", language.unwrap_or("fa").into()),
    ]);
    db::insert::<User>(db, &mut tx, values).await?;
    tx.commit().await?;
    if db_status.is_some() {
        invalidate_user_status_cache(user_id);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum DebitError {
    #[error("amount must be positive")]
    NegativeAmount,
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

pub async fn debit_money_if_sufficient(
    db: &Db,
    user_id: i64,
    amount: i64,
    change: &Change,
) -> Result<Option<i64>, DebitError> {
    if amount < 0 {
        return Err(DebitError::NegativeAmount);
    }
    let mut tx = db.pool().begin().await?;
    let balance = wallet_ledger::debit(db, &mut tx, user_id, amount, change).await?;
    tx.commit().await?;
    Ok(balance)
}

pub async fn get_money(db: &Db, user_id: i64) -> DbResult<i64> {
    let sql = format!("SELECT amount FROM {} WHERE id = ?", user_table(db));
    let row = sqlx::query(&db.sql(&sql))
        .bind(user_id)
        .fetch_optional(db.pool())
        .await?;
    Ok(match row {
        Some(row) => get_opt_i64(&row, "amount")?.unwrap_or(0),
        None => 0,
    })
}

pub async fn all_users(db: &Db) -> DbResult<i64> {
    count_all_users(db).await
}
