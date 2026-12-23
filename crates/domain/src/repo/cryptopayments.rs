use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use pgb_core::Db;
use pgb_core::time::now_secs;
use rand::Rng;

use crate::db::{
    self, DbResult, SqlValue, fetch_models, float_aggregate, get_i64, get_opt_f64_at, get_opt_i64_at,
    get_opt_string, get_opt_string_at, int_aggregate, placeholders,
};
use crate::models::CryptoPayments;
use crate::repo::wallet_ledger::{self, Change, Reason};

use self::shared::{fetch_one_or_none, is_integrity_error, py_float_repr};

pub const UNIQUE_AMOUNT_ATTEMPTS: usize = 10;
const CLASH_YIELD: Duration = Duration::from_millis(100);
// Quiet re-checks before the lower invoice moves itself; a higher invoice that stays put has settled.
const CLASH_MAX_QUIET_YIELDS: usize = 3;
// Upper bound on clash re-checks, so steady unrelated traffic cannot keep one invoice waiting.
const CLASH_MAX_CHECKS: usize = 50;
pub const CRYPTO_INVOICE_TTL_SECONDS: i64 = 30 * 60;
pub const CRYPTO_EXPIRY_GRACE_SECONDS: i64 = 10 * 60;
pub const ORDER_ID_MIN: i64 = 55555;
pub const ORDER_ID_MAX: i64 = 999_999;
const MATCH_TOLERANCE_MICROS: i128 = 1;

pub(crate) mod shared {
    use pgb_core::Db;
    use sqlx::AnyConnection;

    use crate::db::{self, DbResult, Model, SqlValue};

    pub(crate) async fn fetch_one_or_none<M: Model>(
        db: &Db,
        conn: &mut AnyConnection,
        tail: &str,
        binds: Vec<SqlValue>,
    ) -> DbResult<Option<M>> {
        let mut rows = db::fetch_models::<M>(db, conn, tail, binds).await?;
        if rows.len() > 1 {
            return Err(sqlx::Error::Protocol(
                "Multiple rows were found when one or none was required".into(),
            ));
        }
        Ok(rows.pop())
    }

    pub(crate) fn is_integrity_error(err: &sqlx::Error) -> bool {
        err.as_database_error()
            .is_some_and(|db_err| !matches!(db_err.kind(), sqlx::error::ErrorKind::Other))
    }

    pub(crate) fn column_values<M: Model>(fields: Vec<(&str, SqlValue)>) -> Vec<(&str, SqlValue)> {
        fields
            .into_iter()
            .filter(|(key, _)| M::column_kind(key).is_some())
            .collect()
    }

    pub(crate) fn py_float_repr(value: f64) -> String {
        if value.is_nan() {
            return "nan".into();
        }
        if value.is_infinite() {
            return if value > 0.0 { "inf".into() } else { "-inf".into() };
        }
        if value == 0.0 {
            return if value.is_sign_negative() {
                "-0.0".into()
            } else {
                "0.0".into()
            };
        }
        let sci = format!("{value:e}");
        let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
        let exponent: i32 = exponent.parse().unwrap_or(0);
        let negative = mantissa.starts_with('-');
        let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
        let sign = if negative { "-" } else { "" };
        if (-4..16).contains(&exponent) {
            let point = exponent + 1;
            let body = if point <= 0 {
                format!("0.{}{digits}", "0".repeat((-point) as usize))
            } else if point as usize >= digits.len() {
                format!("{digits}{}.0", "0".repeat(point as usize - digits.len()))
            } else {
                format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
            };
            format!("{sign}{body}")
        } else {
            let rest = if digits.len() > 1 {
                format!(".{}", &digits[1..])
            } else {
                String::new()
            };
            let exp_sign = if exponent < 0 { '-' } else { '+' };
            format!("{sign}{}{rest}e{exp_sign}{:02}", &digits[..1], exponent.abs())
        }
    }
}

pub fn amount_micros(value: &str) -> Option<i128> {
    let text = value.trim();
    let (negative, body) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(pos) => (&body[..pos], body[pos + 1..].parse::<i32>().ok()?),
        None => (body, 0),
    };
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if !int_part
        .chars()
        .chain(frac_part.chars())
        .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{int_part}{frac_part}");
    let digits = digits.trim_start_matches('0');
    // value = digits * 10^(exponent - frac_len); micros = value * 10^6
    let scale = exponent - frac_part.len() as i32 + 6;
    if digits.len() > 28 + 6 {
        return None;
    }
    let number: i128 = if digits.is_empty() {
        0
    } else {
        digits.parse().ok()?
    };
    let micros = if scale >= 0 {
        if scale > 30 {
            return None;
        }
        number.checked_mul(10i128.checked_pow(scale as u32)?)?
    } else {
        let divisor = 10i128.checked_pow((-scale) as u32).unwrap_or(i128::MAX);
        let quotient = number / divisor;
        let remainder = number % divisor;
        let twice = remainder.saturating_mul(2);
        if twice > divisor || (twice == divisor && quotient % 2 == 1) {
            quotient + 1
        } else {
            quotient
        }
    };
    // Decimal precision is 28 digits; a quantized value beyond that is InvalidOperation.
    if micros.unsigned_abs() >= 10u128.pow(28) {
        return None;
    }
    Some(if negative { -micros } else { micros })
}

pub fn amounts_clash(left: &str, right: &str) -> bool {
    match (amount_micros(left), amount_micros(right)) {
        (Some(a), Some(b)) => (a - b).abs() <= MATCH_TOLERANCE_MICROS,
        _ => false,
    }
}

pub async fn get_pending_by_arz(db: &Db, arz: &str) -> Vec<CryptoPayments> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<CryptoPayments>(
            db,
            &mut conn,
            "WHERE status = ? AND arz = ?",
            vec!["Pending".into(), arz.to_uppercase().into()],
        )
        .await
    };
    match result.await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!("Loading pending crypto invoices for {arz} failed: {err}");
            Vec::new()
        }
    }
}

pub async fn expire_payment(db: &Db, order_id: i64) -> bool {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let matched = db::update::<CryptoPayments>(
            db,
            &mut tx,
            vec![("status", "Expired".into())],
            "WHERE order_id = ? AND status = ?",
            vec![order_id.into(), "Pending".into()],
        )
        .await?;
        tx.commit().await?;
        DbResult::Ok(matched == 1)
    };
    match result.await {
        Ok(expired) => expired,
        Err(err) => {
            tracing::error!("Expiring crypto invoice {order_id} failed: {err}");
            false
        }
    }
}

pub async fn get_used_tx_hashes(db: &Db, tx_hashes: &[Option<String>]) -> HashSet<String> {
    let wanted: Vec<String> = tx_hashes
        .iter()
        .flatten()
        .filter(|hash| !hash.is_empty())
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if wanted.is_empty() {
        return HashSet::new();
    }
    let sql = format!(
        "SELECT tx_hash FROM cryptopayments WHERE tx_hash IN ({})",
        placeholders(wanted.len())
    );
    let binds = wanted.into_iter().map(SqlValue::from).collect();
    let result = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await;
    match result {
        Ok(rows) => rows
            .iter()
            .filter_map(|row| get_opt_string(row, "tx_hash").ok().flatten())
            .filter(|hash| !hash.is_empty())
            .collect(),
        Err(err) => {
            tracing::warn!("Crypto used-tx pre-check failed, relying on the unique index: {err}");
            HashSet::new()
        }
    }
}

pub async fn approve_and_credit(
    db: &Db,
    order_id: i64,
    total_amount: i64,
    paytime: Option<i64>,
    tx_hash: Option<&str>,
) -> Option<(CryptoPayments, i64)> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let tail = format!("WHERE order_id = ?{}", db::for_update(db.dialect()));
        let payment = fetch_one_or_none::<CryptoPayments>(db, &mut tx, &tail, vec![order_id.into()]).await?;
        let Some(payment) = payment.filter(|p| p.status.as_deref() == Some("Pending")) else {
            tx.commit().await?;
            return DbResult::Ok(None);
        };
        if wallet_ledger::lock_balance(db, &mut tx, payment.user_id)
            .await?
            .is_none()
        {
            tx.commit().await?;
            return Ok(None);
        }
        let mut values = vec![("status", SqlValue::from("Paid"))];
        if let Some(paytime) = paytime.filter(|v| *v != 0) {
            values.push(("paytime", paytime.into()));
        }
        if let Some(hash) = tx_hash.filter(|h| !h.is_empty()) {
            values.push(("tx_hash", hash.into()));
        }
        let claimed = db::update::<CryptoPayments>(
            db,
            &mut tx,
            values,
            "WHERE order_id = ? AND status = ?",
            vec![order_id.into(), "Pending".into()],
        )
        .await?;
        if claimed != 1 {
            tx.commit().await?;
            return Ok(None);
        }
        let new_amount = wallet_ledger::shift(
            db,
            &mut tx,
            payment.user_id,
            total_amount,
            &Change::new(Reason::TopupCrypto).about("crypto", order_id),
        )
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
        let paid =
            db::fetch_model::<CryptoPayments>(db, &mut tx, "WHERE order_id = ?", vec![order_id.into()])
                .await?
                .ok_or(sqlx::Error::RowNotFound)?;
        tx.commit().await?;
        Ok(Some((paid, new_amount)))
    };
    match result.await {
        Ok(outcome) => outcome,
        Err(err) if is_integrity_error(&err) => {
            tracing::warn!(
                "Crypto tx {} already paid another invoice; order {order_id} not credited and left pending",
                tx_hash.unwrap_or("None")
            );
            None
        }
        Err(err) => {
            tracing::error!("Crediting crypto invoice {order_id} failed; nothing credited: {err}");
            None
        }
    }
}

pub async fn allocate_order_id(db: &Db, attempts: usize) -> Option<i64> {
    let mut conn = db.pool().acquire().await.ok()?;
    for _ in 0..attempts {
        let order_id = rand::rng().random_range(ORDER_ID_MIN..=ORDER_ID_MAX);
        let taken = sqlx::query(&db.sql("SELECT order_id FROM cryptopayments WHERE order_id = ?"))
            .bind(order_id)
            .fetch_optional(&mut *conn)
            .await
            .ok()?;
        if taken.is_none() {
            return Some(order_id);
        }
    }
    None
}

pub async fn set_order_msg_id(db: &Db, order_id: i64, msg_id: i64) {
    let Ok(mut conn) = db.pool().acquire().await else {
        return;
    };
    let _ = db::update::<CryptoPayments>(
        db,
        &mut conn,
        vec![("msg_id", msg_id.into())],
        "WHERE order_id = ?",
        vec![order_id.into()],
    )
    .await;
}

fn insert_values(
    order_id: i64,
    user_id: i64,
    arz: Option<String>,
    amount: &str,
    amount_irt: i64,
    createtime: i64,
    msg_id: Option<i64>,
) -> Vec<(&'static str, SqlValue)> {
    vec![
        ("order_id", order_id.into()),
        ("status", "Pending".into()),
        ("user_id", user_id.into()),
        ("arz", arz.into()),
        ("amount", amount.into()),
        ("amount_irt", amount_irt.into()),
        ("paytime", 0i64.into()),
        ("createtime", createtime.into()),
        ("msg_id", msg_id.into()),
    ]
}

async fn pending_rows(db: &Db, arz: &str, exclude_order: Option<i64>) -> DbResult<Vec<(i64, String)>> {
    let mut sql = "SELECT order_id, amount FROM cryptopayments WHERE status = ? AND arz = ?".to_string();
    let mut binds: Vec<SqlValue> = vec!["Pending".into(), arz.into()];
    if let Some(order_id) = exclude_order {
        sql.push_str(" AND order_id != ?");
        binds.push(order_id.into());
    }
    let rows = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                get_i64(row, "order_id")?,
                get_opt_string(row, "amount")?.unwrap_or_default(),
            ))
        })
        .collect()
}

async fn clashing_pending_amounts(
    db: &Db,
    arz: &str,
    order_id: i64,
    amount: &str,
) -> DbResult<(bool, bool, HashSet<String>)> {
    let rows = pending_rows(db, arz, Some(order_id)).await?;
    let clashing: Vec<i64> = rows
        .iter()
        .filter(|(_, value)| amounts_clash(amount, value))
        .map(|(id, _)| *id)
        .collect();
    let others = rows.into_iter().map(|(_, value)| value).collect();
    Ok((
        clashing.iter().any(|id| *id < order_id),
        clashing.iter().any(|id| *id > order_id),
        others,
    ))
}

#[allow(clippy::too_many_arguments)]
pub async fn create_pending_crypto_invoice<F, Fut>(
    db: &Db,
    order_id: i64,
    user_id: i64,
    arz: &str,
    amount_irt: i64,
    createtime: i64,
    mut pick_amount: F,
    msg_id: Option<i64>,
) -> anyhow::Result<Option<f64>>
where
    F: FnMut(HashSet<String>) -> Fut,
    Fut: Future<Output = anyhow::Result<f64>>,
{
    let arz_upper = arz.to_uppercase();
    let reserved: HashSet<String> = match pending_rows(db, &arz_upper, None).await {
        Ok(rows) => rows.into_iter().map(|(_, value)| value).collect(),
        Err(_) => return Ok(None),
    };
    let mut amount = pick_amount(reserved).await?;
    let saved = async {
        let mut tx = db.pool().begin().await?;
        let values = insert_values(
            order_id,
            user_id,
            Some(arz_upper.clone()),
            &py_float_repr(amount),
            amount_irt,
            createtime,
            msg_id,
        );
        db::insert::<CryptoPayments>(db, &mut tx, values).await?;
        tx.commit().await
    };
    if let Err(err) = saved.await {
        tracing::error!("Saving crypto invoice {order_id} failed: {err}");
        return Ok(None);
    }

    let checked: DbResult<Option<f64>> = async {
        let mut moves = 0;
        let mut quiet_yields = 0;
        let mut previous_others: Option<HashSet<String>> = None;
        for _ in 0..CLASH_MAX_CHECKS {
            if moves >= UNIQUE_AMOUNT_ATTEMPTS {
                break;
            }
            let (lower, higher, others) =
                clashing_pending_amounts(db, &arz_upper, order_id, &py_float_repr(amount)).await?;
            if !lower && !higher {
                return Ok(Some(amount));
            }
            if !lower {
                // Keep waiting while the higher invoices are still re-picking.
                quiet_yields = if previous_others.as_ref() != Some(&others) {
                    0
                } else {
                    quiet_yields + 1
                };
                previous_others = Some(others.clone());
                if quiet_yields < CLASH_MAX_QUIET_YIELDS {
                    tokio::time::sleep(CLASH_YIELD).await;
                    continue;
                }
            }
            quiet_yields = 0;
            previous_others = None;
            moves += 1;
            tracing::info!(
                "Crypto amount {} {arz_upper} clashed for order {order_id}; picking another",
                py_float_repr(amount)
            );
            match pick_amount(others).await {
                Ok(next) => amount = next,
                Err(_) => break,
            }
            let mut tx = db.pool().begin().await?;
            db::update::<CryptoPayments>(
                db,
                &mut tx,
                vec![("amount", py_float_repr(amount).into())],
                "WHERE order_id = ? AND status = ?",
                vec![order_id.into(), "Pending".into()],
            )
            .await?;
            tx.commit().await?;
        }
        Ok(None)
    }
    .await;
    match checked {
        Ok(Some(amount)) => return Ok(Some(amount)),
        Ok(None) => {}
        Err(err) => tracing::error!("Checking crypto invoice {order_id} amount failed: {err}"),
    }

    tracing::warn!("No unique {arz_upper} amount for crypto invoice {order_id}; invoice dropped");
    let removed = async {
        let mut tx = db.pool().begin().await?;
        db::delete::<CryptoPayments>(
            db,
            &mut tx,
            "WHERE order_id = ? AND status = ?",
            vec![order_id.into(), "Pending".into()],
        )
        .await?;
        tx.commit().await
    };
    if let Err(err) = removed.await {
        tracing::error!("Removing unsaved crypto invoice {order_id} failed: {err}");
    }
    Ok(None)
}

pub async fn count_pending_orders(db: &Db, user_id: i64) -> i64 {
    let since = now_secs() - CRYPTO_INVOICE_TTL_SECONDS - CRYPTO_EXPIRY_GRACE_SECONDS;
    let result = async {
        let mut conn = db.pool().acquire().await?;
        db::fetch_int(
            db,
            &mut conn,
            "SELECT COUNT(*) FROM cryptopayments WHERE user_id = ? AND status = ? AND createtime >= ?",
            vec![user_id.into(), "Pending".into(), since.into()],
        )
        .await
    };
    result.await.ok().flatten().unwrap_or(0)
}

pub async fn get_user_all_crypto_transactions(
    db: &Db,
    user_id: i64,
    limit: Option<i64>,
) -> Vec<CryptoPayments> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        let mut tail = "WHERE user_id = ? ORDER BY createtime DESC".to_string();
        let mut binds: Vec<SqlValue> = vec![user_id.into()];
        if let Some(limit) = limit {
            tail.push_str(" LIMIT ?");
            binds.push(limit.into());
        }
        fetch_models::<CryptoPayments>(db, &mut conn, &tail, binds).await
    };
    result.await.unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CurrencyBreakdown {
    pub arz: String,
    pub count: i64,
    pub crypto_sum: f64,
    pub amount_irt: i64,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct CryptoBreakdown {
    pub count: i64,
    pub total_amount: i64,
    pub currencies: Vec<CurrencyBreakdown>,
}

async fn breakdown(db: &Db, cond: &str, binds: Vec<SqlValue>) -> CryptoBreakdown {
    let dialect = db.dialect();
    let sql = format!(
        "SELECT arz, COUNT(*), {}, {} FROM cryptopayments WHERE {cond} GROUP BY arz ORDER BY SUM(amount_irt) DESC",
        float_aggregate(dialect, "SUM(CAST(amount AS FLOAT))"),
        int_aggregate(dialect, "SUM(amount_irt)"),
    );
    let rows = match db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await
    {
        Ok(rows) => rows,
        Err(_) => return CryptoBreakdown::default(),
    };
    let mut out = CryptoBreakdown::default();
    for row in &rows {
        let parsed = (|| -> DbResult<CurrencyBreakdown> {
            Ok(CurrencyBreakdown {
                arz: get_opt_string_at(row, 0)?
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| "UNKNOWN".into())
                    .to_uppercase(),
                count: get_opt_i64_at(row, 1)?.unwrap_or(0),
                crypto_sum: get_opt_f64_at(row, 2)?.unwrap_or(0.0),
                amount_irt: get_opt_i64_at(row, 3)?.unwrap_or(0),
            })
        })();
        let Ok(currency) = parsed else {
            return CryptoBreakdown::default();
        };
        out.count += currency.count;
        out.total_amount += currency.amount_irt;
        out.currencies.push(currency);
    }
    out
}

pub async fn get_crypto_period_breakdown(db: &Db, start_ts: i64, end_ts: Option<i64>) -> CryptoBreakdown {
    let mut cond = "status = ? AND paytime >= ?".to_string();
    let mut binds: Vec<SqlValue> = vec!["Paid".into(), start_ts.into()];
    if let Some(end) = end_ts {
        cond.push_str(" AND paytime < ?");
        binds.push(end.into());
    }
    breakdown(db, &cond, binds).await
}

pub async fn get_global_crypto_breakdown(db: &Db) -> CryptoBreakdown {
    breakdown(db, "status = ?", vec!["Paid".into()]).await
}
