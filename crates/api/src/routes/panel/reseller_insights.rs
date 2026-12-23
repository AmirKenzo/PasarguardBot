use axum::extract::State;
use indexmap::IndexMap;
use pgb_core::time::now_secs;
use pgb_domain::pyfmt::{py_round, py_round_ndigits};
use pgb_domain::repo::reseller_accounts::EXPIRABLE_STATUSES;
use pgb_domain::repo::{reseller_events, settings as settings_repo};
use pgb_services::Ctx;
use pgb_services::reseller::accounts::grace_seconds;
use pgb_services::reseller::runway::{BURNING_MODES, estimate_runways};
use serde_json::Value;

use super::resellers::{event_row, snapshot_row};
use crate::auth::panel;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{PanelRequest, page_meta};
use crate::models::panel::resellers::{
    PanelResellerDayPoint, PanelResellerEventsRequest, PanelResellerEventsResponse, PanelResellerExpiringRow,
    PanelResellerLedgerRequest, PanelResellerLedgerResponse, PanelResellerOverviewResponse,
    PanelResellerRevenue, PanelResellerRunwayRow,
};
use crate::panel_ops::resellers::ledger::describe_charges;
use crate::panel_ops::resellers::queries;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

const REVENUE_DAYS: usize = 30;
const SERIES_DAYS: usize = 14;
const EXPIRING_WINDOW: i64 = 3 * 86400;
const AT_RISK_MIN_HOURS: i64 = 24;
const AT_RISK_LIMIT: usize = 50;

const SALE_EVENT_KINDS: [&str; 5] = ["purchase", "renew", "capacity", "extra_days", "extra_volume"];
const EVENT_KINDS: [&str; 27] = [
    "purchase",
    "import",
    "renew",
    "extend",
    "capacity",
    "extra_days",
    "extra_volume",
    "max_users",
    "data_limit",
    "plan_change",
    "panel_sync",
    "usage_forgiven",
    "pause",
    "resume",
    "admin_pause",
    "admin_resume",
    "suspend",
    "reactivate",
    "usage_cap_set",
    "usage_cap_hit",
    "password",
    "low_balance",
    "price_change",
    "expiry_reminder",
    "expire",
    "purge",
    "delete",
];

pub fn router() -> Router {
    Router::new()
        .post("/panel/resellers/overview", reseller_overview)
        .post("/panel/resellers/ledger", reseller_ledger)
        .post("/panel/resellers/events", reseller_events_list)
}

fn event_amount(data: &serde_json::Map<String, Value>) -> i64 {
    let amount = match data.get("amount") {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float.trunc() as i64)),
        Some(Value::Bool(flag)) => Some(i64::from(*flag)),
        Some(Value::String(text)) if !text.is_empty() => text.trim().parse().ok(),
        _ => Some(0),
    };
    amount.unwrap_or(0).max(0)
}

fn revenue(payg: &[i64], sales: &[i64], days: usize) -> PanelResellerRevenue {
    let tail = |values: &[i64]| -> i64 { values[values.len().saturating_sub(days)..].iter().sum() };
    let (payg_total, sales_total) = (tail(payg), tail(sales));
    PanelResellerRevenue {
        payg: payg_total,
        sales: sales_total,
        total: payg_total + sales_total,
    }
}

async fn reseller_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelResellerOverviewResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload, |_| async move {
        let ctx: &Ctx = state;
        let db = &ctx.app.db;
        let now = now_secs();
        let settings = settings_repo::get_settings(db).await;
        let mut response = PanelResellerOverviewResponse {
            sale_enabled: settings
                .as_deref()
                .is_some_and(|settings| settings.flag("reseller_sale_mode")),
            ..PanelResellerOverviewResponse::default()
        };

        let mut by_status: IndexMap<String, i64> = IndexMap::new();
        let mut by_mode: IndexMap<String, i64> = IndexMap::new();
        for (status, mode, count) in queries::reseller_breakdown(db).await? {
            response.total += count;
            *by_status.entry(status).or_insert(0) += count;
            *by_mode.entry(mode).or_insert(0) += count;
        }
        response.by_status = by_status;
        response.by_mode = by_mode;

        let boundaries =
            pgb_domain::format::periods::tehran_day_boundaries(REVENUE_DAYS as i64, chrono::Utc::now());
        let payg = queries::reseller_billed_buckets(db, &boundaries).await?;
        let mut sales = vec![0i64; REVENUE_DAYS];
        let (first, last) = (boundaries[0], boundaries[boundaries.len() - 1]);
        for event in queries::reseller_events_between(db, first, last, &SALE_EVENT_KINDS).await? {
            let index = boundaries.partition_point(|start| *start <= event.created_at);
            if let Some(slot) = index.checked_sub(1).and_then(|i| sales.get_mut(i)) {
                *slot += event_amount(&reseller_events::load_data(&event));
            }
        }
        response.revenue_today = revenue(&payg, &sales, 1);
        response.revenue_7d = revenue(&payg, &sales, 7);
        response.revenue_30d = revenue(&payg, &sales, REVENUE_DAYS);
        response.series = (REVENUE_DAYS - SERIES_DAYS..REVENUE_DAYS)
            .map(|index| PanelResellerDayPoint {
                ts: boundaries[index],
                payg: payg[index],
                sales: sales[index],
            })
            .collect();

        let burning = queries::burning_resellers(db, &BURNING_MODES).await?;
        let mut user_ids: Vec<i64> = burning.iter().map(|account| account.telegram_id).collect();
        user_ids.sort_unstable();
        user_ids.dedup();
        let balances = queries::user_balances(db, &user_ids).await?;
        let balances = balances.into_iter().collect();
        let runways = estimate_runways(ctx, &burning, &balances).await;
        response.burn_per_hour = py_round(runways.iter().map(|(_, runway)| runway.burn_per_hour).sum());
        let warn_hours = settings
            .as_deref()
            .and_then(|settings| settings.get_i64("reseller_low_balance_hours"))
            .filter(|hours| *hours != 0)
            .unwrap_or(6);
        response.low_runway_hours = AT_RISK_MIN_HOURS.max(warn_hours);
        let mut usernames: IndexMap<i64, Vec<String>> = IndexMap::new();
        for account in &burning {
            usernames
                .entry(account.telegram_id)
                .or_default()
                .push(account.username.clone());
        }
        let low = response.low_runway_hours as f64;
        let mut at_risk: Vec<PanelResellerRunwayRow> = runways
            .iter()
            .filter_map(|(telegram_id, runway)| {
                let hours = runway.hours_left.filter(|hours| *hours < low)?;
                Some(PanelResellerRunwayRow {
                    telegram_id: *telegram_id,
                    balance: runway.balance,
                    burn_per_hour: py_round(runway.burn_per_hour),
                    hours_left: Some(py_round_ndigits(hours, 2)),
                    accounts: usernames.get(telegram_id).cloned().unwrap_or_default(),
                })
            })
            .collect();
        at_risk.sort_by(|a, b| {
            a.hours_left
                .unwrap_or(0.0)
                .total_cmp(&b.hours_left.unwrap_or(0.0))
        });
        at_risk.truncate(AT_RISK_LIMIT);
        response.at_risk = at_risk;

        let grace = grace_seconds(settings.as_deref());
        let mut accounts =
            queries::resellers_expiring(db, now + EXPIRING_WINDOW, &EXPIRABLE_STATUSES).await?;
        accounts.extend(queries::resellers_expiring(db, now + grace, &["expired"]).await?);
        let mut expiring: Vec<PanelResellerExpiringRow> = accounts
            .iter()
            .map(|account| {
                let expiration = account.expiration_time.unwrap_or(0);
                PanelResellerExpiringRow {
                    code: account.code,
                    telegram_id: account.telegram_id,
                    username: account.username.clone(),
                    status: account.status.clone(),
                    expiration_time: expiration,
                    purge_at: (account.status == "expired").then_some(expiration + grace),
                }
            })
            .collect();
        expiring.sort_by_key(|row| row.purge_at.filter(|v| *v != 0).unwrap_or(row.expiration_time));
        response.expiring = expiring;

        let (events, _) = reseller_events::list_events(db, None, None, None, 12, 0).await;
        response.recent_events = events.iter().map(event_row).collect();
        Ok(response)
    })
    .await
    .map(Json)
}

async fn reseller_ledger(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerLedgerRequest>,
) -> ApiResult<Json<PanelResellerLedgerResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let db = &state.app.db;
        let (rows, total, billed) = queries::reseller_ledger(
            db,
            queries::LedgerFilter {
                account_code: payload.account_code,
                telegram_id: payload.telegram_id,
                since: payload.since,
                until: payload.until,
                page: payload.page,
                per_page: payload.limit,
            },
        )
        .await?;
        let snapshots: Vec<_> = rows.iter().map(|(snapshot, _)| snapshot.clone()).collect();
        let entries = describe_charges(db, &snapshots).await;
        Ok(PanelResellerLedgerResponse {
            rows: entries
                .iter()
                .zip(&rows)
                .map(|(entry, (_, account))| snapshot_row(entry, account.as_ref()))
                .collect(),
            total_billed: billed,
            meta: page_meta(total, payload.page, payload.limit),
            ..PanelResellerLedgerResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn reseller_events_list(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerEventsRequest>,
) -> ApiResult<Json<PanelResellerEventsResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |_| async move {
        let kinds: Vec<&str> = payload
            .kinds
            .iter()
            .map(String::as_str)
            .filter(|kind| EVENT_KINDS.contains(kind))
            .collect();
        let (events, total) = reseller_events::list_events(
            &state.app.db,
            payload.account_code,
            payload.telegram_id,
            (!kinds.is_empty()).then_some(kinds.as_slice()),
            payload.limit,
            (payload.page - 1) * payload.limit,
        )
        .await;
        Ok(PanelResellerEventsResponse {
            events: events.iter().map(event_row).collect(),
            kinds: EVENT_KINDS.iter().map(|kind| kind.to_string()).collect(),
            meta: page_meta(total, payload.page, payload.limit),
            ..PanelResellerEventsResponse::default()
        })
    })
    .await
    .map(Json)
}
