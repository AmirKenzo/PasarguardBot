use std::collections::HashMap;

use indexmap::IndexMap;
use pgb_core::Db;
use pgb_core::db::Dialect;
use pgb_domain::db::{
    self as dbx, DbResult, SqlValue, fetch_model, fetch_models, get_opt_i64_at, get_opt_string_at,
    int_aggregate, placeholders, quote,
};
use pgb_domain::models::{
    DiscountCode, Panels, Plan, ReferralReward, ResellerAccount, ResellerBillingSnapshot, ResellerEvent,
    ResellerPlan,
};
use sqlx::any::AnyRow;

fn page_bounds(page: i64, per_page: i64) -> (i64, i64) {
    ((page.max(1) - 1) * per_page, per_page)
}

fn where_clause(filters: &[String]) -> String {
    if filters.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", filters.join(" AND "))
    }
}

fn text_cast(dialect: Dialect, column: &str) -> String {
    match dialect {
        Dialect::MySql => format!("CAST({column} AS CHAR)"),
    }
}

async fn rows(db: &Db, sql: &str, binds: Vec<SqlValue>) -> DbResult<Vec<AnyRow>> {
    dbx::bind_all(sqlx::query(&db.sql(sql)), binds)
        .fetch_all(db.pool())
        .await
}

async fn models<M: dbx::Model>(db: &Db, tail: &str, binds: Vec<SqlValue>) -> DbResult<Vec<M>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<M>(db, &mut conn, tail, binds).await
}

async fn model<M: dbx::Model>(db: &Db, tail: &str, binds: Vec<SqlValue>) -> DbResult<Option<M>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<M>(db, &mut conn, tail, binds).await
}

async fn count(db: &Db, sql: &str, binds: Vec<SqlValue>) -> DbResult<i64> {
    let mut conn = db.pool().acquire().await?;
    Ok(dbx::fetch_int(db, &mut conn, sql, binds).await?.unwrap_or(0))
}

fn int_at(row: &AnyRow, index: usize) -> DbResult<i64> {
    Ok(get_opt_i64_at(row, index)?.unwrap_or(0))
}

fn in_list<T: Into<SqlValue> + Copy>(values: &[T]) -> (String, Vec<SqlValue>) {
    (
        placeholders(values.len()),
        values.iter().map(|value| (*value).into()).collect(),
    )
}

fn str_list(values: &[&str]) -> (String, Vec<SqlValue>) {
    (
        placeholders(values.len()),
        values.iter().map(|value| SqlValue::from(*value)).collect(),
    )
}

fn bucket_index(column: &str, starts: &[i64]) -> String {
    if starts.len() < 2 {
        return "0".into();
    }
    let whens: Vec<String> = (1..starts.len())
        .rev()
        .map(|index| format!("WHEN {column} >= {} THEN {index}", starts[index]))
        .collect();
    format!("CASE {} ELSE 0 END", whens.join(" "))
}

pub async fn list_panels(db: &Db) -> DbResult<Vec<Panels>> {
    let mut panels: Vec<Panels> = models(db, "ORDER BY code", vec![]).await?;
    panels.retain(|panel| panel.kind().supports_resellers());
    Ok(panels)
}

pub async fn get_panel(db: &Db, code: i64) -> DbResult<Option<Panels>> {
    model(db, "WHERE code = ?", vec![code.into()]).await
}

pub async fn panel_names(db: &Db) -> DbResult<IndexMap<i64, String>> {
    Ok(list_panels(db)
        .await?
        .into_iter()
        .map(|panel| (panel.code, panel.name))
        .collect())
}

pub async fn panel_names_for(db: &Db, codes: &[i64]) -> DbResult<HashMap<i64, String>> {
    if codes.is_empty() {
        return Ok(HashMap::new());
    }
    let (marks, binds) = in_list(codes);
    let sql = format!("SELECT code, name FROM panels WHERE code IN ({marks})");
    let rows = rows(db, &sql, binds).await?;
    rows.iter()
        .map(|row| Ok((int_at(row, 0)?, get_opt_string_at(row, 1)?.unwrap_or_default())))
        .collect()
}

fn plan_order(sort: &str) -> &'static str {
    match sort {
        "oldest" => "id ASC",
        "price_asc" => "price ASC",
        "price_desc" => "price DESC",
        "volume_asc" => "storage ASC",
        "volume_desc" => "storage DESC",
        "duration_asc" => "duration ASC",
        "duration_desc" => "duration DESC",
        _ => "id DESC",
    }
}

pub async fn list_plans(
    db: &Db,
    panel: &str,
    page: i64,
    per_page: i64,
    sort: &str,
) -> DbResult<(Vec<Plan>, i64)> {
    let (offset, limit) = page_bounds(page, per_page);
    let mut where_sql = String::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if !panel.is_empty()
        && panel.chars().all(|ch| ch.is_ascii_digit())
        && let Ok(code) = panel.parse::<i64>()
    {
        where_sql = "WHERE panel_code = ?".into();
        binds.push(code.into());
    }
    let total = count(
        db,
        &format!("SELECT COUNT(*) FROM plans {where_sql}"),
        binds.clone(),
    )
    .await?;
    binds.push(limit.into());
    binds.push(offset.into());
    let tail = format!("{where_sql} ORDER BY {} LIMIT ? OFFSET ?", plan_order(sort));
    let plans = models(db, tail.trim_start(), binds).await?;
    Ok((plans, total))
}

pub async fn get_plan(db: &Db, plan_id: i64) -> DbResult<Option<Plan>> {
    model(db, "WHERE id = ?", vec![plan_id.into()]).await
}

pub struct ResellerFilter<'a> {
    pub status: &'a str,
    pub q: &'a str,
    pub panel_code: Option<i64>,
    pub pricing_mode: &'a str,
    pub page: i64,
    pub per_page: i64,
}

pub async fn list_resellers(db: &Db, filter: ResellerFilter<'_>) -> DbResult<(Vec<ResellerAccount>, i64)> {
    let (offset, limit) = page_bounds(filter.page, filter.per_page);
    let mut filters = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if !filter.status.is_empty() {
        filters.push("status = ?".to_string());
        binds.push(filter.status.into());
    }
    if let Some(code) = filter.panel_code.filter(|code| *code != 0) {
        filters.push("panel_code = ?".to_string());
        binds.push(code.into());
    }
    if !filter.pricing_mode.is_empty() {
        filters.push("pricing_mode = ?".to_string());
        binds.push(filter.pricing_mode.into());
    }
    if !filter.q.is_empty() {
        let like = format!("%{}%", filter.q);
        filters.push(format!(
            "(username LIKE ? OR {} LIKE ?)",
            text_cast(db.dialect(), "telegram_id")
        ));
        binds.push(like.clone().into());
        binds.push(like.into());
    }
    let where_sql = where_clause(&filters);
    let total = count(
        db,
        &format!("SELECT COUNT(*) FROM reseller_accounts {where_sql}"),
        binds.clone(),
    )
    .await?;
    binds.push(limit.into());
    binds.push(offset.into());
    let tail = format!("{where_sql} ORDER BY code DESC LIMIT ? OFFSET ?");
    Ok((models(db, tail.trim_start(), binds).await?, total))
}

pub async fn get_reseller(db: &Db, code: i64) -> DbResult<Option<ResellerAccount>> {
    model(db, "WHERE code = ?", vec![code.into()]).await
}

pub async fn reseller_snapshots(db: &Db, code: i64) -> DbResult<Vec<ResellerBillingSnapshot>> {
    models(
        db,
        "WHERE account_code = ? ORDER BY snapshot_at DESC, id DESC LIMIT ?",
        vec![code.into(), 20i64.into()],
    )
    .await
}

pub async fn reseller_breakdown(db: &Db) -> DbResult<Vec<(String, String, i64)>> {
    let rows = rows(
        db,
        "SELECT status, pricing_mode, COUNT(*) FROM reseller_accounts GROUP BY status, pricing_mode",
        vec![],
    )
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                get_opt_string_at(row, 0)?.unwrap_or_else(|| "None".into()),
                get_opt_string_at(row, 1)?.unwrap_or_else(|| "None".into()),
                int_at(row, 2)?,
            ))
        })
        .collect()
}

pub async fn burning_resellers(db: &Db, modes: &[&str]) -> DbResult<Vec<ResellerAccount>> {
    let (marks, mut binds) = str_list(modes);
    binds.insert(0, "active".into());
    models(
        db,
        &format!("WHERE status = ? AND pricing_mode IN ({marks})"),
        binds,
    )
    .await
}

pub async fn resellers_expiring(db: &Db, until: i64, statuses: &[&str]) -> DbResult<Vec<ResellerAccount>> {
    let (marks, status_binds) = str_list(statuses);
    let mut binds = vec![SqlValue::from(until)];
    binds.extend(status_binds);
    binds.push(100i64.into());
    models(
        db,
        &format!(
            "WHERE expiration_time IS NOT NULL AND expiration_time <= ? AND status IN ({marks}) \
             ORDER BY expiration_time ASC LIMIT ?"
        ),
        binds,
    )
    .await
}

pub async fn user_balances(db: &Db, user_ids: &[i64]) -> DbResult<IndexMap<i64, i64>> {
    if user_ids.is_empty() {
        return Ok(IndexMap::new());
    }
    let (marks, binds) = in_list(user_ids);
    let sql = format!(
        "SELECT id, amount FROM {} WHERE id IN ({marks})",
        quote(db.dialect(), "user")
    );
    let rows = rows(db, &sql, binds).await?;
    rows.iter()
        .map(|row| Ok((int_at(row, 0)?, int_at(row, 1)?)))
        .collect()
}

pub async fn reseller_billed_buckets(db: &Db, boundaries: &[i64]) -> DbResult<Vec<i64>> {
    let mut totals = vec![0i64; boundaries.len().saturating_sub(1)];
    let (Some(first), Some(last)) = (boundaries.first(), boundaries.last()) else {
        return Ok(totals);
    };
    let key = bucket_index("snapshot_at", &boundaries[..boundaries.len() - 1]);
    let sql = format!(
        "SELECT per_row.bucket, {} FROM (SELECT {key} AS bucket, billed_amount AS amount \
         FROM reseller_billing_snapshots WHERE snapshot_at >= ? AND snapshot_at < ? \
         AND billed_amount > 0) per_row GROUP BY per_row.bucket",
        int_aggregate(db.dialect(), "COALESCE(SUM(per_row.amount), 0)")
    );
    for row in rows(db, &sql, vec![(*first).into(), (*last).into()]).await? {
        let index = usize::try_from(int_at(&row, 0)?).unwrap_or(0);
        if let Some(slot) = totals.get_mut(index) {
            *slot += int_at(&row, 1)?;
        }
    }
    Ok(totals)
}

pub async fn reseller_events_between(
    db: &Db,
    since: i64,
    until: i64,
    kinds: &[&str],
) -> DbResult<Vec<ResellerEvent>> {
    let (marks, kind_binds) = str_list(kinds);
    let mut binds = vec![SqlValue::from(since), SqlValue::from(until)];
    binds.extend(kind_binds);
    models(
        db,
        &format!("WHERE created_at >= ? AND created_at < ? AND kind IN ({marks})"),
        binds,
    )
    .await
}

pub struct LedgerFilter {
    pub account_code: Option<i64>,
    pub telegram_id: Option<i64>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub page: i64,
    pub per_page: i64,
}

pub type LedgerRows = Vec<(ResellerBillingSnapshot, Option<ResellerAccount>)>;

pub async fn reseller_ledger(db: &Db, filter: LedgerFilter) -> DbResult<(LedgerRows, i64, i64)> {
    let dialect = db.dialect();
    let (offset, limit) = page_bounds(filter.page, filter.per_page);
    let mut filters = vec!["s.billed_amount > 0".to_string()];
    let mut binds: Vec<SqlValue> = Vec::new();
    if let Some(code) = filter.account_code.filter(|v| *v != 0) {
        filters.push("s.account_code = ?".into());
        binds.push(code.into());
    }
    if let Some(id) = filter.telegram_id.filter(|v| *v != 0) {
        filters.push("a.telegram_id = ?".into());
        binds.push(id.into());
    }
    if let Some(since) = filter.since.filter(|v| *v != 0) {
        filters.push("s.snapshot_at >= ?".into());
        binds.push(since.into());
    }
    if let Some(until) = filter.until.filter(|v| *v != 0) {
        filters.push("s.snapshot_at < ?".into());
        binds.push(until.into());
    }
    let from = format!(
        "reseller_billing_snapshots s LEFT OUTER JOIN reseller_accounts a ON a.code = s.account_code {}",
        where_clause(&filters)
    );
    let totals = rows(
        db,
        &format!(
            "SELECT COUNT(*), {} FROM {from}",
            int_aggregate(dialect, "COALESCE(SUM(s.billed_amount), 0)")
        ),
        binds.clone(),
    )
    .await?;
    let (total, billed) = match totals.first() {
        Some(row) => (int_at(row, 0)?, int_at(row, 1)?),
        None => (0, 0),
    };
    binds.push(limit.into());
    binds.push(offset.into());
    let sql = format!(
        "SELECT {} FROM {from} ORDER BY s.snapshot_at DESC, s.id DESC LIMIT ? OFFSET ?",
        dbx::select_list::<ResellerBillingSnapshot>(dialect, Some("s"))
    );
    let snapshots: Vec<ResellerBillingSnapshot> = rows(db, &sql, binds)
        .await?
        .iter()
        .map(<ResellerBillingSnapshot as dbx::Model>::from_row)
        .collect::<DbResult<_>>()?;
    let mut codes: Vec<i64> = snapshots.iter().map(|s| s.account_code).collect();
    codes.sort_unstable();
    codes.dedup();
    let accounts: HashMap<i64, ResellerAccount> = if codes.is_empty() {
        HashMap::new()
    } else {
        let (marks, code_binds) = in_list(&codes);
        models::<ResellerAccount>(db, &format!("WHERE code IN ({marks})"), code_binds)
            .await?
            .into_iter()
            .map(|account| (account.code, account))
            .collect()
    };
    let rows = snapshots
        .into_iter()
        .map(|snapshot| {
            let account = accounts.get(&snapshot.account_code).cloned();
            (snapshot, account)
        })
        .collect();
    Ok((rows, total, billed))
}

pub async fn reseller_plan_link_counts(db: &Db) -> DbResult<HashMap<i64, i64>> {
    let rows = rows(
        db,
        "SELECT plan_id, COUNT(*) FROM reseller_accounts WHERE plan_id IS NOT NULL GROUP BY plan_id",
        vec![],
    )
    .await?;
    rows.iter()
        .map(|row| Ok((int_at(row, 0)?, int_at(row, 1)?)))
        .collect()
}

pub async fn list_reseller_plans(db: &Db) -> DbResult<Vec<ResellerPlan>> {
    models(db, "ORDER BY panel_code, id", vec![]).await
}

pub async fn get_reseller_plan(db: &Db, plan_id: i64) -> DbResult<Option<ResellerPlan>> {
    model(db, "WHERE id = ?", vec![plan_id.into()]).await
}

pub async fn count_accounts_by_plan(db: &Db, plan_id: i64) -> DbResult<i64> {
    count(
        db,
        "SELECT COUNT(*) FROM reseller_accounts WHERE plan_id = ?",
        vec![plan_id.into()],
    )
    .await
}

pub async fn list_discounts(db: &Db, page: i64, per_page: i64) -> DbResult<(Vec<DiscountCode>, i64)> {
    let (offset, limit) = page_bounds(page, per_page);
    let total = count(db, "SELECT COUNT(*) FROM discount_codes", vec![]).await?;
    let rows = models(
        db,
        "ORDER BY id DESC LIMIT ? OFFSET ?",
        vec![limit.into(), offset.into()],
    )
    .await?;
    Ok((rows, total))
}

pub async fn get_discount(db: &Db, code_id: i64) -> DbResult<Option<DiscountCode>> {
    model(db, "WHERE id = ?", vec![code_id.into()]).await
}

pub async fn get_discount_by_code(db: &Db, code: &str) -> DbResult<Option<DiscountCode>> {
    model(db, "WHERE code = ?", vec![code.into()]).await
}

pub struct RewardPage {
    pub rows: Vec<ReferralReward>,
    pub total: i64,
    pub paid: i64,
    pub bonus: i64,
}

pub async fn referral_rewards(db: &Db, page: i64, per_page: i64) -> DbResult<RewardPage> {
    let dialect = db.dialect();
    let (offset, limit) = page_bounds(page, per_page);
    let total = count(db, "SELECT COUNT(*) FROM referral_rewards", vec![]).await?;
    let paid = count(
        db,
        &format!(
            "SELECT {} FROM referral_rewards",
            int_aggregate(dialect, "COALESCE(SUM(reward_amount), 0)")
        ),
        vec![],
    )
    .await?;
    let bonus = count(
        db,
        &format!(
            "SELECT {} FROM referral_rewards",
            int_aggregate(dialect, "COALESCE(SUM(bonus_amount), 0)")
        ),
        vec![],
    )
    .await?;
    let rows = models(
        db,
        "ORDER BY id DESC LIMIT ? OFFSET ?",
        vec![limit.into(), offset.into()],
    )
    .await?;
    Ok(RewardPage {
        rows,
        total,
        paid,
        bonus,
    })
}
