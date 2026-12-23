use pgb_domain::models::ResellerBillingSnapshot;
use pgb_domain::repo::bot_reseller::GB;
use pgb_domain::repo::reseller_billing_snapshots;

use crate::Ctx;

#[derive(Debug, Clone)]
pub struct LedgerEntry {
    pub id: i64,
    pub account_code: i64,
    pub kind: &'static str,
    pub charged_at: i64,
    pub amount: i64,
    pub period_start: Option<i64>,
    pub used_bytes: Option<i64>,
    pub minutes: Option<i64>,
    pub unit_price: Option<f64>,
    pub rate_estimated: bool,
    pub panel_counter: i64,
    pub is_debt: bool,
}

fn usage_since(counter: i64, previous: Option<&ResellerBillingSnapshot>) -> i64 {
    let Some(previous) = previous else {
        return counter.max(0);
    };
    let last = previous.used_traffic;
    if counter < last {
        counter.max(0)
    } else {
        counter - last
    }
}

pub async fn describe_charges(ctx: &Ctx, rows: &[ResellerBillingSnapshot]) -> Vec<LedgerEntry> {
    let missing: Vec<ResellerBillingSnapshot> = rows
        .iter()
        .filter(|row| row.billed_minutes.is_none() && row.used_bytes.is_none())
        .cloned()
        .collect();
    let previous = reseller_billing_snapshots::get_previous_usage_snapshots(&ctx.app.db, &missing).await;

    rows.iter()
        .map(|row| {
            let amount = row.billed_amount;
            let counter = row.used_traffic;
            let is_debt = row.is_debt.unwrap_or(false);
            if let Some(minutes) = row.billed_minutes {
                let mut rate = row.unit_price;
                let estimated = rate.is_none();
                if rate.is_none() && minutes != 0 {
                    rate = Some(amount as f64 * 60.0 / minutes as f64);
                }
                return LedgerEntry {
                    id: row.id,
                    account_code: row.account_code,
                    kind: "hourly",
                    charged_at: row.snapshot_at,
                    amount,
                    period_start: Some(row.snapshot_at),
                    used_bytes: None,
                    minutes: Some(minutes),
                    unit_price: rate,
                    rate_estimated: estimated && rate.is_some(),
                    panel_counter: counter,
                    is_debt,
                };
            }
            let (used, start) = match row.used_bytes {
                Some(used) => (used, row.period_start),
                None => {
                    let prior = previous.get(&row.id);
                    (usage_since(counter, prior), prior.map(|prior| prior.snapshot_at))
                }
            };
            let mut rate = row.unit_price;
            let estimated = rate.is_none();
            if rate.is_none() && used != 0 {
                rate = Some(amount as f64 / (used as f64 / GB as f64));
            }
            LedgerEntry {
                id: row.id,
                account_code: row.account_code,
                kind: "usage",
                charged_at: row.snapshot_at,
                amount,
                period_start: start,
                used_bytes: Some(used),
                minutes: None,
                unit_price: rate,
                rate_estimated: estimated && rate.is_some(),
                panel_counter: counter,
                is_debt,
            }
        })
        .collect()
}
