use pgb_core::Db;
use pgb_core::db::Dialect;
use pgb_core::i18n::{fa, fa_with};
use pgb_core::time::now_secs;
use pgb_domain::db::{
    self as dbx, SqlValue, fetch_models, get_opt_i64_at, get_opt_string_at, int_aggregate, quote,
};
use pgb_domain::models::consts::bot_reseller::GRANT_PENDING;
use pgb_domain::models::enums::TransactionStatus;
use pgb_domain::models::{AuditLog, Transaction};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo;
use pgb_services::Ctx;
use pgb_services::billing::direct_pay;
use pgb_services::payments::manual_card::format_named;
use pgb_services::payments::support::{py_str, send_text};
use pgb_telegram::ParseMode;
use serde_json::{Map, Value};

use pgb_services::payments::stats::{Buckets, PaidWindow, daily_totals, gateway_totals};

use crate::auth::panel::PanelActor;

pub fn json_dumps(value: &Value) -> String {
    pgb_domain::pyfmt::json_dumps_unicode(value)
}

fn clip(text: &str, max: usize) -> Option<String> {
    let clipped: String = text.chars().take(max).collect();
    (!clipped.is_empty()).then_some(clipped)
}

#[derive(Debug, Clone, Default)]
pub struct AuditRecord {
    pub actor_id: Option<i64>,
    pub actor_username: Option<String>,
    pub action: String,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub detail: Option<Value>,
    pub ip: Option<String>,
}

impl AuditRecord {
    pub fn new(actor: &PanelActor, action: &str) -> Self {
        Self {
            actor_id: Some(actor.user_id),
            actor_username: Some(actor.username()),
            action: action.to_string(),
            ip: Some(actor.ip.clone()),
            ..Self::default()
        }
    }

    pub async fn save(self, db: &Db) {
        if let Err(err) = write_audit(db, &self).await {
            tracing::error!(
                "audit: could not write the audit entry for {}: {err}",
                self.action
            );
        }
    }
}

async fn write_audit(db: &Db, record: &AuditRecord) -> Result<(), sqlx::Error> {
    let detail = record
        .detail
        .as_ref()
        .filter(|detail| dbx::json_truthy(detail))
        .map(json_dumps);
    let mut conn = db.pool().acquire().await?;
    dbx::insert::<AuditLog>(
        db,
        &mut conn,
        vec![
            ("actor_id", record.actor_id.into()),
            (
                "actor_username",
                record
                    .actor_username
                    .as_deref()
                    .and_then(|name| clip(name, 64))
                    .into(),
            ),
            (
                "action",
                record.action.chars().take(64).collect::<String>().into(),
            ),
            (
                "target_type",
                record
                    .target_type
                    .as_deref()
                    .and_then(|kind| clip(kind, 40))
                    .into(),
            ),
            (
                "target_id",
                record.target_id.as_deref().and_then(|id| clip(id, 64)).into(),
            ),
            ("detail", detail.into()),
            ("ip", record.ip.as_deref().and_then(|ip| clip(ip, 64)).into()),
            ("created_at", now_secs().into()),
        ],
    )
    .await?;
    Ok(())
}

pub async fn audit(
    db: &Db,
    actor: &PanelActor,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<String>,
    detail: Option<Value>,
) {
    let mut record = AuditRecord::new(actor, action);
    record.target_type = target_type.map(str::to_string);
    record.target_id = target_id;
    record.detail = detail;
    record.save(db).await;
}

pub async fn audit_entries(
    db: &Db,
    page: i64,
    limit: i64,
    action: &str,
    actor_id: Option<i64>,
) -> Result<(Vec<AuditLog>, i64), sqlx::Error> {
    let offset = (page.max(1) - 1) * limit;
    let mut filters: Vec<String> = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if !action.is_empty() {
        filters.push("action = ?".into());
        binds.push(action.chars().take(64).collect::<String>().into());
    }
    if let Some(actor_id) = actor_id {
        filters.push("actor_id = ?".into());
        binds.push(actor_id.into());
    }
    let condition = if filters.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", filters.join(" AND "))
    };
    let mut conn = db.pool().acquire().await?;
    let total = dbx::fetch_int(
        db,
        &mut conn,
        &format!("SELECT COUNT(*) FROM audit_logs {condition}"),
        binds.clone(),
    )
    .await?
    .unwrap_or(0);
    binds.push(limit.into());
    binds.push(offset.into());
    let rows = fetch_models::<AuditLog>(
        db,
        &mut conn,
        &format!("{condition} ORDER BY id DESC LIMIT ? OFFSET ?"),
        binds,
    )
    .await?;
    Ok((rows, total))
}

pub async fn audit_actions(db: &Db) -> Result<Vec<String>, sqlx::Error> {
    let rows = sqlx::query("SELECT DISTINCT action FROM audit_logs")
        .fetch_all(db.pool())
        .await?;
    let mut names = rows
        .iter()
        .map(|row| get_opt_string_at(row, 0).map(Option::unwrap_or_default))
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    Ok(names)
}

async fn count(db: &Db, sql: &str, binds: Vec<SqlValue>) -> Result<i64, sqlx::Error> {
    let mut conn = db.pool().acquire().await?;
    Ok(dbx::fetch_int(db, &mut conn, sql, binds).await?.unwrap_or(0))
}

async fn pending_manual_count(db: &Db) -> Result<i64, sqlx::Error> {
    let sql = "SELECT COUNT(*) FROM transactions WHERE status = ? AND method = ?";
    count(db, sql, vec![TransactionStatus::Pending.into(), "manual".into()]).await
}

pub async fn sidebar_badges(db: &Db) -> anyhow::Result<Map<String, Value>> {
    let mut badges = Map::new();
    let pending = pending_manual_count(db).await?;
    if pending != 0 {
        badges.insert("transactions".into(), pending.into());
    }
    let requests = repo::bot_reseller::count_grants(db, GRANT_PENDING).await?;
    if requests != 0 {
        badges.insert("bot_resellers".into(), requests.into());
    }
    Ok(badges)
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct DashboardStats {
    pub users_total: i64,
    pub users_blocked: i64,
    pub users_today: i64,
    pub wallet_total: i64,
    pub services_total: i64,
    pub services_active: i64,
    pub services_expired: i64,
    pub income_today: i64,
    pub income_month: i64,
    pub pending_tx: i64,
    pub panels_total: i64,
    pub resellers_active: i64,
}

pub async fn dashboard_stats(db: &Db) -> anyhow::Result<DashboardStats> {
    use pgb_domain::format::periods::day_start_ts;

    let now = now_secs();
    let today_start = day_start_ts(0);
    let (today, month) = tokio::try_join!(
        gateway_totals(
            db,
            PaidWindow {
                start_ts: Some(today_start),
                ..PaidWindow::default()
            }
        ),
        gateway_totals(
            db,
            PaidWindow {
                start_ts: Some(now - 30 * 86_400),
                ..PaidWindow::default()
            }
        ),
    )?;
    let dialect = db.dialect();
    let user_table = quote(dialect, "user");
    let users_total = count(db, &format!("SELECT COUNT(*) FROM {user_table}"), vec![]).await?;
    let users_blocked = count(
        db,
        &format!("SELECT COUNT(*) FROM {user_table} WHERE status IN (?, ?, ?)"),
        vec!["ban".into(), "BlockedBot".into(), "DeleteAccount".into()],
    )
    .await?;
    let users_today = count(
        db,
        &format!("SELECT COUNT(*) FROM {user_table} WHERE time_s >= ?"),
        vec![today_start.into()],
    )
    .await?;
    let wallet_total = count(
        db,
        &format!(
            "SELECT {} FROM {user_table}",
            int_aggregate(dialect, "COALESCE(SUM(amount), 0)")
        ),
        vec![],
    )
    .await?;
    let services_total = count(db, "SELECT COUNT(*) FROM services", vec![]).await?;
    let services_active = count(
        db,
        "SELECT COUNT(*) FROM services WHERE enable = ? \
         AND (expiration_time IS NULL OR expiration_time > ?)",
        vec![true.into(), now.into()],
    )
    .await?;
    let pending_tx = pending_manual_count(db).await?;
    let panels_total = count(db, "SELECT COUNT(*) FROM panels", vec![]).await?;
    let resellers_active = count(
        db,
        "SELECT COUNT(*) FROM reseller_accounts WHERE status = ?",
        vec!["active".into()],
    )
    .await?;
    Ok(DashboardStats {
        users_total,
        users_blocked,
        users_today,
        wallet_total,
        services_total,
        services_active,
        services_expired: (services_total - services_active).max(0),
        income_today: today.get("total").total_amount,
        income_month: month.get("total").total_amount,
        pending_tx,
        panels_total,
        resellers_active,
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DayPoint {
    pub ts: i64,
    pub revenue: i64,
    pub signups: i64,
}

pub async fn daily_series(db: &Db, days: i64) -> anyhow::Result<Vec<DayPoint>> {
    let revenue = daily_totals(db, days).await?;
    let start = revenue.first().map_or(0, |day| day.day_start);
    let mut points: Vec<DayPoint> = revenue
        .iter()
        .map(|day| DayPoint {
            ts: day.day_start,
            revenue: day.total_amount,
            signups: 0,
        })
        .collect();
    let starts: Vec<i64> = points.iter().map(|point| point.ts).collect();
    let buckets = Buckets::new("u.time_s", &starts);
    let sql = format!(
        "SELECT per_user.bucket, COUNT(*) FROM (SELECT {} AS bucket FROM {} AS u WHERE u.time_s >= ?) \
         AS per_user GROUP BY per_user.bucket",
        int_aggregate(db.dialect(), &buckets.key),
        quote(db.dialect(), "user")
    );
    let rows = sqlx::query(&db.sql(&sql))
        .bind(start)
        .fetch_all(db.pool())
        .await?;
    for row in &rows {
        let key = get_opt_i64_at(row, 0)?.unwrap_or(0);
        if let Some(point) = points.get_mut(buckets.index(key)) {
            point.signups += get_opt_i64_at(row, 1)?.unwrap_or(0);
        }
    }
    Ok(points)
}

#[derive(Debug, Clone)]
pub struct UnifiedRow {
    pub raw_id: String,
    pub source: String,
    pub method: String,
    pub user_id: Option<i64>,
    pub amount: Option<i64>,
    pub status: String,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct UnifiedFilter {
    pub tx_id: String,
    pub user_id: String,
    pub amount: String,
    pub method: String,
    pub status: String,
    pub days: i64,
}

fn id_text(dialect: Dialect, column: &str) -> String {
    match dialect {
        Dialect::MySql => format!("CAST({column} AS CHAR)"),
    }
}

fn decimal_digits(text: &str) -> Option<i64> {
    if text.is_empty() {
        return None;
    }
    let mut digits = String::with_capacity(text.len());
    for ch in text.chars() {
        let value = match ch {
            '0'..='9' => ch as u32 - '0' as u32,
            '\u{6f0}'..='\u{6f9}' => ch as u32 - 0x6f0,
            '\u{660}'..='\u{669}' => ch as u32 - 0x660,
            _ => return None,
        };
        digits.push(char::from_digit(value, 10)?);
    }
    digits.parse().ok()
}

const UNIFIED_STATUSES: [&str; 5] = ["approved", "rejected", "needs_fix", "pending", "expired"];

struct PaymentTable {
    source: &'static str,
    table: &'static str,
    id: &'static str,
    amount: &'static str,
    created_at: &'static str,
    method: &'static str,
    statuses: &'static [(&'static str, &'static str)],
    other_status: &'static str,
}

const PAYMENT_TABLES: [PaymentTable; 5] = [
    PaymentTable {
        source: "tx",
        table: "transactions",
        id: "id",
        amount: "amount",
        created_at: "created_at",
        method: "CASE WHEN method = 'manual' THEN 'manual_card' \
                 WHEN method = 'auto' THEN 'auto_card' ELSE method END",
        statuses: &[
            ("approved", "'approved'"),
            ("rejected", "'rejected'"),
            ("needs_fix", "'needs_fix'"),
        ],
        other_status: "pending",
    },
    PaymentTable {
        source: "crypto",
        table: "cryptopayments",
        id: "order_id",
        amount: "amount_irt",
        created_at: "createtime",
        method: "'crypto'",
        statuses: &[("approved", "'Paid'"), ("pending", "'Pending'")],
        other_status: "expired",
    },
    PaymentTable {
        source: "stars",
        table: "stars_transactions",
        id: "id",
        amount: "amount",
        created_at: "created_at",
        method: "'stars'",
        statuses: &[("approved", "'approved'"), ("pending", "'pending'")],
        other_status: "expired",
    },
    PaymentTable {
        source: "tonpays",
        table: "tonpays_invoices",
        id: "id",
        amount: "amount",
        created_at: "created_at",
        method: "'tonpays'",
        statuses: &[
            ("approved", "'completed'"),
            ("pending", "'pending', 'processing', 'need_action'"),
            ("rejected", "'rejected'"),
        ],
        other_status: "expired",
    },
    PaymentTable {
        source: "ir_gateway",
        table: "ir_gateway_payments",
        id: "id",
        amount: "amount",
        created_at: "created_at",
        method: "gateway",
        statuses: &[
            ("approved", "'completed'"),
            ("pending", "'pending'"),
            ("rejected", "'failed'"),
        ],
        other_status: "expired",
    },
];

impl PaymentTable {
    fn status(&self) -> String {
        let cases: String = self
            .statuses
            .iter()
            .map(|(shown, values)| format!("WHEN status IN ({values}) THEN '{shown}' "))
            .collect();
        format!("CASE {cases}ELSE '{}' END", self.other_status)
    }

    fn filter(
        &self,
        dialect: Dialect,
        filter: &UnifiedFilter,
        since: Option<i64>,
    ) -> (String, Vec<SqlValue>) {
        let mut conditions: Vec<String> = Vec::new();
        let mut binds: Vec<SqlValue> = Vec::new();
        for (column, value) in [(self.id, &filter.tx_id), ("user_id", &filter.user_id)] {
            let value = pgb_domain::pyfmt::py_strip(value);
            if value.is_empty() {
                continue;
            }
            match value.parse::<i64>().ok().filter(|n| n.to_string() == value) {
                Some(number) => {
                    conditions.push(format!("{column} = ?"));
                    binds.push(number.into());
                }
                None => {
                    conditions.push(format!("{} = ?", id_text(dialect, column)));
                    binds.push(value.into());
                }
            }
        }
        if let Some(amount) = decimal_digits(pgb_domain::pyfmt::py_strip(&filter.amount)) {
            conditions.push(format!("{} = ?", self.amount));
            binds.push(amount.into());
        }
        if !filter.method.is_empty() {
            conditions.push(format!("{} = ?", self.method));
            binds.push(filter.method.clone().into());
        }
        let status = filter.status.as_str();
        if let Some((_, values)) = self.statuses.iter().find(|(shown, _)| *shown == status) {
            conditions.push(format!("status IN ({values})"));
        } else if status != self.other_status && UNIFIED_STATUSES.contains(&status) {
            conditions.push("1 = 0".into());
        } else if !status.is_empty() {
            conditions.push(format!("{} = ?", self.status()));
            binds.push(status.into());
        }
        if let Some(since) = since {
            conditions.push(format!("{} >= ?", self.created_at));
            binds.push(since.into());
        }
        if conditions.is_empty() {
            return (String::new(), binds);
        }
        (format!(" WHERE {}", conditions.join(" AND ")), binds)
    }
}

async fn count_unified(db: &Db, filter: &UnifiedFilter, since: Option<i64>) -> Result<i64, sqlx::Error> {
    let mut counts = Vec::with_capacity(PAYMENT_TABLES.len());
    let mut binds = Vec::new();
    for payments in &PAYMENT_TABLES {
        let (condition, values) = payments.filter(db.dialect(), filter, since);
        counts.push(format!("(SELECT COUNT(*) FROM {}{condition})", payments.table));
        binds.extend(values);
    }
    let mut conn = db.pool().acquire().await?;
    let sql = format!("SELECT {}", counts.join(" + "));
    Ok(dbx::fetch_int(db, &mut conn, &sql, binds).await?.unwrap_or(0))
}

pub async fn unified_rows(
    db: &Db,
    filter: &UnifiedFilter,
    since: Option<i64>,
    limit: i64,
    offset: i64,
) -> Result<Vec<UnifiedRow>, sqlx::Error> {
    let dialect = db.dialect();
    let mut branches = Vec::with_capacity(PAYMENT_TABLES.len());
    let mut binds = Vec::new();
    for (branch, payments) in PAYMENT_TABLES.iter().enumerate() {
        let (condition, values) = payments.filter(dialect, filter, since);
        branches.push(format!(
            "SELECT * FROM (SELECT {raw_id} AS raw_id, '{source}' AS source, {method} AS method, \
             user_id AS user_id, {amount} AS amount, {status} AS status, \
             {created_at} AS created_at, {branch} AS branch, {id} AS row_id \
             FROM {table}{condition} ORDER BY {created_at} DESC, {id} LIMIT ?) AS page_{source}",
            raw_id = id_text(dialect, payments.id),
            source = payments.source,
            method = payments.method,
            amount = payments.amount,
            status = payments.status(),
            created_at = payments.created_at,
            id = payments.id,
            table = payments.table,
        ));
        binds.extend(values);
        binds.push((offset + limit).into());
    }
    binds.push(limit.into());
    binds.push(offset.into());
    let sql = format!(
        "SELECT unified_tx.raw_id, unified_tx.source, unified_tx.method, unified_tx.user_id, \
         unified_tx.amount, unified_tx.status, unified_tx.created_at FROM ({}) AS unified_tx \
         ORDER BY unified_tx.created_at DESC, unified_tx.branch, unified_tx.row_id \
         LIMIT ? OFFSET ?",
        branches.join(" UNION ALL ")
    );
    let rows = dbx::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await?;
    rows.iter()
        .map(|row| {
            Ok(UnifiedRow {
                raw_id: get_opt_string_at(row, 0)?.unwrap_or_default(),
                source: get_opt_string_at(row, 1)?.unwrap_or_default(),
                method: get_opt_string_at(row, 2)?.unwrap_or_default(),
                user_id: get_opt_i64_at(row, 3)?,
                amount: get_opt_i64_at(row, 4)?,
                status: get_opt_string_at(row, 5)?.unwrap_or_default(),
                created_at: get_opt_i64_at(row, 6)?,
            })
        })
        .collect()
}

pub async fn list_unified_transactions(
    db: &Db,
    filter: &UnifiedFilter,
    page: i64,
    per_page: i64,
) -> Result<(Vec<UnifiedRow>, i64), sqlx::Error> {
    let offset = (page.max(1) - 1) * per_page;
    let since = (filter.days > 0).then(|| now_secs() - filter.days * 86_400);
    let total = count_unified(db, filter, since).await?;
    let rows = unified_rows(db, filter, since, per_page, offset).await?;
    Ok((rows, total))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TransactionStats {
    pub pending: i64,
    pub approved_7d: i64,
    pub rejected_7d: i64,
    pub approved_volume_7d: i64,
}

pub async fn transaction_stats(db: &Db) -> anyhow::Result<TransactionStats> {
    let week_ago = now_secs() - 7 * 86_400;
    let paid_week = gateway_totals(
        db,
        PaidWindow {
            start_ts: Some(week_ago),
            ..PaidWindow::default()
        },
    )
    .await?;
    let pending = pending_manual_count(db).await?;
    let rejected = UnifiedFilter {
        status: "rejected".into(),
        ..UnifiedFilter::default()
    };
    let rejected_7d = count_unified(db, &rejected, Some(week_ago)).await?;
    let total = paid_week.get("total");
    Ok(TransactionStats {
        pending,
        approved_7d: total.count,
        rejected_7d,
        approved_volume_7d: total.total_amount,
    })
}

async fn notify_tx_user(ctx: &Ctx, user_id: i64, text: &str) {
    if let Err(err) = send_text(ctx, user_id, text, ParseMode::CustomMarkdown, None).await {
        tracing::info!("panel: could not notify user {user_id}: {err}");
    }
}

async fn active_card(db: &Db) -> anyhow::Result<(String, String)> {
    let cards = repo::cards::get_all_cards(db).await?;
    let card = cards.into_iter().find(|card| card.active == Some(true));
    let name = card
        .as_ref()
        .map(|card| card.name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| fa("api_transactions.card_holder_not_set").to_string());
    let number = card
        .as_ref()
        .map(|card| card.number.clone())
        .filter(|number| !number.is_empty())
        .unwrap_or_else(|| fa("api_transactions.card_holder_not_set").to_string());
    Ok((name, number))
}

pub async fn approve_transaction(ctx: &Ctx, actor: &PanelActor, tx_id: i64) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let Some(tx) = repo::transactions::get(db, tx_id).await? else {
        return Ok(false);
    };
    if tx.status != TransactionStatus::Pending {
        return Ok(false);
    }
    let settings = repo::settings::get_settings(db).await;
    let flag = |key: &str| settings.as_ref().is_some_and(|s| s.flag(key));
    let bonus_percent = settings
        .as_ref()
        .and_then(|s| s.get_i64("manual_bonus_percent"))
        .unwrap_or(0);
    let Some(result) =
        repo::transactions::approve_manual(db, &tx, flag("manual_bonus_enabled"), bonus_percent).await?
    else {
        return Ok(false);
    };
    audit(
        db,
        actor,
        "tx_approve",
        Some("transaction"),
        Some(tx_id.to_string()),
        Some(serde_json::json!({"amount": tx.amount, "bonus": result.bonus})),
    )
    .await;
    let percent_text = settings
        .as_ref()
        .and_then(|s| s.get("manual_bonus_percent"))
        .map(|value| py_str(&value))
        .unwrap_or_else(|| "None".to_string());
    let bonus_line = if result.bonus > 0 {
        fa_with(
            "api_transactions.approved_bonus",
            &[
                ("bonus", &fmt_int_commas(result.bonus)),
                ("percent", &percent_text),
                ("total", &fmt_int_commas(result.total)),
            ],
        )
    } else {
        String::new()
    };
    let template = direct_pay::bot_text(ctx, tx.user_id, "manual_card_approved_message").await;
    let message = format_named(
        &template,
        &[
            ("user_id", tx.user_id.to_string()),
            ("amount", fmt_int_commas(tx.amount)),
            ("bonus_line", bonus_line),
        ],
    )?;
    notify_tx_user(ctx, tx.user_id, &message).await;
    Ok(true)
}

async fn close_transaction(
    db: &Db,
    tx: &Transaction,
    status: TransactionStatus,
    clear_schedule: bool,
) -> anyhow::Result<bool> {
    let mut set: Vec<(&str, SqlValue)> = vec![("status", status.into()), ("completed_at", now_secs().into())];
    if clear_schedule {
        set.push(("auto_approve_at", SqlValue::null_int()));
        set.push(("auto_approve_rule_id", SqlValue::null_int()));
    }
    let mut conn = db.pool().acquire().await?;
    // An approval may have landed since the row was read; closing it then would tell a customer
    // who was already credited that the payment was refused.
    let tail = "WHERE id = ? AND status = ?";
    let binds = vec![tx.id.into(), TransactionStatus::Pending.into()];
    let closed = dbx::update::<Transaction>(db, &mut conn, set, tail, binds).await?;
    Ok(closed > 0)
}

pub async fn reject_transaction(ctx: &Ctx, actor: &PanelActor, tx_id: i64) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let Some(tx) = repo::transactions::get(db, tx_id).await? else {
        return Ok(false);
    };
    if tx.status != TransactionStatus::Pending {
        return Ok(false);
    }
    if !close_transaction(db, &tx, TransactionStatus::Rejected, false).await? {
        return Ok(false);
    }
    repo::manual_auto_approve_rules::cancel_schedule(db, tx_id).await?;
    audit(
        db,
        actor,
        "tx_reject",
        Some("transaction"),
        Some(tx_id.to_string()),
        Some(serde_json::json!({"amount": tx.amount})),
    )
    .await;
    let template = direct_pay::bot_text(ctx, tx.user_id, "manual_card_rejected_message").await;
    let message = format_named(&template, &[("amount", fmt_int_commas(tx.amount))])?;
    notify_tx_user(ctx, tx.user_id, &message).await;
    Ok(true)
}

pub async fn request_receipt_fix_transaction(
    ctx: &Ctx,
    actor: &PanelActor,
    tx_id: i64,
) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let Some(tx) = repo::transactions::get(db, tx_id).await? else {
        return Ok(false);
    };
    if tx.status != TransactionStatus::Pending {
        return Ok(false);
    }
    if !close_transaction(db, &tx, TransactionStatus::NeedsReceiptFix, true).await? {
        return Ok(false);
    }
    repo::manual_auto_approve_rules::cancel_schedule(db, tx_id).await?;
    repo::receipt_hash::delete_by_transaction_id(db, tx_id).await?;
    audit(
        db,
        actor,
        "tx_request_fix",
        Some("transaction"),
        Some(tx_id.to_string()),
        Some(serde_json::json!({"amount": tx.amount})),
    )
    .await;
    let (card_name, card_number) = active_card(db).await?;
    let template = direct_pay::bot_text(ctx, tx.user_id, "manual_card_receipt_fix_message").await;
    let message = format_named(
        &template,
        &[
            ("amount", fmt_int_commas(tx.amount)),
            ("amount_toman", fmt_int_commas(tx.amount)),
            ("amount_rial", fmt_int_commas(tx.amount * 10)),
            ("current_card_name", card_name),
            ("current_card_number", card_number),
        ],
    )?;
    notify_tx_user(ctx, tx.user_id, &message).await;
    Ok(true)
}

pub async fn report_card_mismatch_transaction(
    ctx: &Ctx,
    actor: &PanelActor,
    tx_id: i64,
) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let Some(tx) = repo::transactions::get(db, tx_id).await? else {
        return Ok(false);
    };
    if tx.status != TransactionStatus::Pending {
        return Ok(false);
    }
    audit(
        db,
        actor,
        "tx_card_mismatch",
        Some("transaction"),
        Some(tx_id.to_string()),
        Some(serde_json::json!({"amount": tx.amount})),
    )
    .await;
    let (card_name, card_number) = active_card(db).await?;
    let template = direct_pay::bot_text(ctx, tx.user_id, "manual_card_card_mismatch_message").await;
    let message = format_named(
        &template,
        &[
            ("current_card_name", card_name),
            ("current_card_number", card_number),
            ("amount", fmt_int_commas(tx.amount)),
            ("amount_toman", fmt_int_commas(tx.amount)),
            ("amount_rial", fmt_int_commas(tx.amount * 10)),
        ],
    )?;
    notify_tx_user(ctx, tx.user_id, &message).await;
    Ok(true)
}

pub struct TonPaysStats {
    pub paid: i64,
    pub amount: i64,
    pub open: i64,
    pub failed: i64,
}

pub async fn tonpays_stats(db: &Db, since: i64) -> anyhow::Result<TonPaysStats> {
    let amount_sql = format!(
        "SELECT {} FROM tonpays_invoices WHERE status = 'completed' AND paid_at >= ?",
        int_aggregate(db.dialect(), "COALESCE(SUM(amount), 0)")
    );
    let (paid, amount, open, failed) = tokio::try_join!(
        count(
            db,
            "SELECT COUNT(*) FROM tonpays_invoices WHERE status = 'completed' AND paid_at >= ?",
            vec![since.into()],
        ),
        count(db, &amount_sql, vec![since.into()],),
        count(
            db,
            "SELECT COUNT(*) FROM tonpays_invoices WHERE status IN ('pending', 'processing', 'need_action')",
            vec![],
        ),
        count(
            db,
            "SELECT COUNT(*) FROM tonpays_invoices WHERE status IN ('rejected', 'expired', 'canceled') AND updated_at >= ?",
            vec![since.into()],
        ),
    )?;
    Ok(TonPaysStats {
        paid,
        amount,
        open,
        failed,
    })
}
