use pgb_core::Db;
use pgb_core::i18n::fa;
use pgb_domain::db::{self as dbx, SqlValue, get_opt_i64_at, get_opt_string_at, int_aggregate};
use serde_json::{Map, Value, json};

pub const IR_GATEWAYS: [&str; 2] = ["zarinpal", "zibal"];
pub const GATEWAYS: [&str; 6] = ["manual", "crypto", "stars", "tonpays", "zarinpal", "zibal"];

pub fn gateway_label(key: &str) -> &'static str {
    match key {
        "manual" => fa("payment_gateways.manual"),
        "crypto" => fa("payment_gateways.crypto"),
        "stars" => fa("payment_gateways.stars"),
        "tonpays" => "TonPays",
        "zarinpal" => fa("payment_gateways.zarinpal"),
        "zibal" => fa("payment_gateways.zibal"),
        _ => "",
    }
}

pub fn gateway_emoji(key: &str) -> &'static str {
    match key {
        "manual" => "💳",
        "crypto" => "💎",
        "stars" => "⭐",
        "tonpays" => "💠",
        "zarinpal" => "🟡",
        "zibal" => "🔵",
        _ => "",
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GatewayTotal {
    pub count: i64,
    pub total_amount: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Totals(pub Vec<(&'static str, GatewayTotal)>);

impl Totals {
    pub fn empty() -> Self {
        Self(
            GATEWAYS
                .iter()
                .chain(std::iter::once(&"total"))
                .map(|key| (*key, GatewayTotal::default()))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> GatewayTotal {
        self.0
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, total)| *total)
            .unwrap_or_default()
    }

    fn slot(&mut self, key: &str) -> Option<&mut GatewayTotal> {
        self.0
            .iter_mut()
            .find(|(name, _)| *name == key)
            .map(|(_, total)| total)
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        for (key, total) in &self.0 {
            out.insert(
                (*key).to_string(),
                json!({"count": total.count, "total_amount": total.total_amount}),
            );
        }
        Value::Object(out)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PaidWindow {
    pub start_ts: Option<i64>,
    pub end_ts: Option<i64>,
    pub user_id: Option<i64>,
}

fn bounded(
    select: String,
    paid_at: &str,
    user_col: &str,
    window: PaidWindow,
    binds: &mut Vec<SqlValue>,
) -> String {
    let mut sql = select;
    if let Some(start) = window.start_ts {
        sql.push_str(&format!(" AND {paid_at} >= ?"));
        binds.push(start.into());
    }
    if let Some(end) = window.end_ts {
        sql.push_str(&format!(" AND {paid_at} < ?"));
        binds.push(end.into());
    }
    if let Some(user_id) = window.user_id {
        sql.push_str(&format!(" AND {user_col} = ?"));
        binds.push(user_id.into());
    }
    sql
}

pub fn paid_payments_sql(window: PaidWindow) -> (String, Vec<SqlValue>) {
    let mut binds = Vec::new();
    let mut branches = Vec::new();

    let tx_paid = "COALESCE(transactions.completed_at, transactions.created_at)";
    binds.push(SqlValue::from("approved"));
    binds.push(SqlValue::from("manual"));
    branches.push(bounded(
        format!(
            "SELECT 'manual' AS gateway, \
             transactions.user_id AS user_id, transactions.amount AS amount, {tx_paid} AS paid_at \
             FROM transactions WHERE transactions.status = ? AND transactions.method = ?"
        ),
        tx_paid,
        "transactions.user_id",
        window,
        &mut binds,
    ));

    let crypto_paid = "CASE WHEN COALESCE(cryptopayments.paytime, 0) > 0 THEN cryptopayments.paytime \
                       ELSE cryptopayments.createtime END";
    binds.push(SqlValue::from("Paid"));
    branches.push(bounded(
        format!(
            "SELECT 'crypto' AS gateway, cryptopayments.user_id AS user_id, \
             cryptopayments.amount_irt AS amount, {crypto_paid} AS paid_at \
             FROM cryptopayments WHERE cryptopayments.status = ?"
        ),
        crypto_paid,
        "cryptopayments.user_id",
        window,
        &mut binds,
    ));

    let ir_paid = "COALESCE(ir_gateway_payments.paid_at, ir_gateway_payments.created_at)";
    binds.push(SqlValue::from("completed"));
    binds.push(SqlValue::from(false));
    branches.push(bounded(
        format!(
            "SELECT ir_gateway_payments.gateway AS gateway, ir_gateway_payments.user_id AS user_id, \
             ir_gateway_payments.amount AS amount, {ir_paid} AS paid_at \
             FROM ir_gateway_payments WHERE ir_gateway_payments.status = ? \
             AND ir_gateway_payments.sandbox = ?"
        ),
        ir_paid,
        "ir_gateway_payments.user_id",
        window,
        &mut binds,
    ));

    for (table, gateway, status) in [
        ("stars_transactions", "stars", "approved"),
        ("tonpays_invoices", "tonpays", "completed"),
    ] {
        let paid = format!("COALESCE({table}.paid_at, {table}.created_at)");
        binds.push(SqlValue::from(status));
        branches.push(bounded(
            format!(
                "SELECT '{gateway}' AS gateway, {table}.user_id AS user_id, \
                 {table}.amount AS amount, {paid} AS paid_at FROM {table} WHERE {table}.status = ?"
            ),
            &paid,
            &format!("{table}.user_id"),
            window,
            &mut binds,
        ));
    }
    (branches.join(" UNION ALL "), binds)
}

pub async fn gateway_totals(db: &Db, window: PaidWindow) -> Result<Totals, sqlx::Error> {
    let dialect = db.dialect();
    let (union, binds) = paid_payments_sql(window);
    let sql = format!(
        "SELECT paid_payments.gateway, COUNT(*), {} FROM ({union}) AS paid_payments \
         GROUP BY paid_payments.gateway",
        int_aggregate(dialect, "COALESCE(SUM(paid_payments.amount), 0)")
    );
    let rows = dbx::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await?;
    let mut totals = Totals::empty();
    for row in &rows {
        let gateway = get_opt_string_at(row, 0)?.unwrap_or_default();
        if let Some(slot) = totals.slot(&gateway) {
            slot.count = get_opt_i64_at(row, 1)?.unwrap_or(0);
            slot.total_amount = get_opt_i64_at(row, 2)?.unwrap_or(0);
        }
    }
    let (count, amount) = GATEWAYS.iter().fold((0, 0), |(count, amount), key| {
        let total = totals.get(key);
        (count + total.count, amount + total.total_amount)
    });
    if let Some(slot) = totals.slot("total") {
        slot.count = count;
        slot.total_amount = amount;
    }
    Ok(totals)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DayTotal {
    pub day_start: i64,
    pub count: i64,
    pub total_amount: i64,
}

pub struct Buckets {
    pub key: String,
    first: i64,
    step: Option<i64>,
    size: usize,
}

impl Buckets {
    pub fn new(column: &str, starts: &[i64]) -> Self {
        let first = starts.first().copied().unwrap_or(0);
        let step = (starts.len() >= 2)
            .then(|| starts[1] - starts[0])
            .filter(|step| *step > 0 && starts.windows(2).all(|pair| pair[1] - pair[0] == *step));
        let key = match step {
            Some(step) => format!("{column} - ({column} - {first}) % {step}"),
            None if starts.len() < 2 => "0".to_string(),
            None => {
                let whens: Vec<String> = (1..starts.len())
                    .rev()
                    .map(|index| format!("WHEN {column} >= {} THEN {index}", starts[index]))
                    .collect();
                format!("CASE {} ELSE 0 END", whens.join(" "))
            }
        };
        Self {
            key,
            first,
            step,
            size: starts.len(),
        }
    }

    pub fn index(&self, key: i64) -> usize {
        match self.step {
            None => usize::try_from(key).unwrap_or(0),
            Some(step) => {
                let index = (key - self.first).div_euclid(step);
                usize::try_from(index)
                    .unwrap_or(0)
                    .min(self.size.saturating_sub(1))
            }
        }
    }
}

pub async fn daily_totals(db: &Db, days: i64) -> Result<Vec<DayTotal>, sqlx::Error> {
    let dialect = db.dialect();
    let boundaries = pgb_domain::format::periods::tehran_day_boundaries(days.max(1), chrono::Utc::now());
    let end_ts = boundaries.last().copied().unwrap_or(0);
    let starts = boundaries[..boundaries.len().saturating_sub(1)].to_vec();
    let window = PaidWindow {
        start_ts: starts.first().copied(),
        end_ts: Some(end_ts),
        user_id: None,
    };
    let (union, binds) = paid_payments_sql(window);
    let buckets = Buckets::new("paid_payments.paid_at", &starts);
    let sql = format!(
        "SELECT per_row.bucket, COUNT(*), {} FROM (SELECT {} AS bucket, paid_payments.amount AS amount \
         FROM ({union}) AS paid_payments) AS per_row GROUP BY per_row.bucket",
        int_aggregate(dialect, "COALESCE(SUM(per_row.amount), 0)"),
        int_aggregate(dialect, &buckets.key),
    );
    let rows = dbx::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await?;
    let mut out: Vec<DayTotal> = starts
        .iter()
        .map(|start| DayTotal {
            day_start: *start,
            ..DayTotal::default()
        })
        .collect();
    for row in &rows {
        let key = get_opt_i64_at(row, 0)?.unwrap_or(0);
        if let Some(bucket) = out.get_mut(buckets.index(key)) {
            bucket.count += get_opt_i64_at(row, 1)?.unwrap_or(0);
            bucket.total_amount += get_opt_i64_at(row, 2)?.unwrap_or(0);
        }
    }
    Ok(out)
}

pub async fn top_users(
    db: &Db,
    window: PaidWindow,
    limit: i64,
    by_count: bool,
) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    let dialect = db.dialect();
    let (union, mut binds) = paid_payments_sql(window);
    let order = if by_count {
        "tx_count DESC, total_amount DESC"
    } else {
        "total_amount DESC, tx_count DESC"
    };
    let sql = format!(
        "SELECT paid_payments.user_id, {} AS total_amount, COUNT(*) AS tx_count \
         FROM ({union}) AS paid_payments GROUP BY paid_payments.user_id ORDER BY {order} LIMIT ?",
        int_aggregate(dialect, "COALESCE(SUM(paid_payments.amount), 0)")
    );
    binds.push(limit.into());
    let rows = dbx::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_all(db.pool())
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                get_opt_i64_at(row, 0)?.unwrap_or(0),
                get_opt_i64_at(row, 1)?.unwrap_or(0),
                get_opt_i64_at(row, 2)?.unwrap_or(0),
            ))
        })
        .collect()
}

pub async fn payment_edge(db: &Db, latest: bool) -> Result<Option<(i64, i64)>, sqlx::Error> {
    let (union, binds) = paid_payments_sql(PaidWindow::default());
    let order = if latest { "DESC" } else { "ASC" };
    let sql = format!(
        "SELECT paid_payments.user_id, paid_payments.paid_at FROM ({union}) AS paid_payments \
         ORDER BY paid_payments.paid_at {order} LIMIT ?"
    );
    let mut binds = binds;
    binds.push(1_i64.into());
    let row = dbx::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_optional(db.pool())
        .await?;
    match row {
        Some(row) => Ok(Some((
            get_opt_i64_at(&row, 0)?.unwrap_or(0),
            get_opt_i64_at(&row, 1)?.unwrap_or(0),
        ))),
        None => Ok(None),
    }
}
