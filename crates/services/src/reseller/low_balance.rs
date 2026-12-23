use std::time::Instant;

use pgb_core::i18n::{fa, fa_with};
use pgb_domain::models::ResellerAccount;
use pgb_domain::pyfmt::{fmt_int_commas, py_round, py_round_ndigits};
use pgb_domain::repo::{reseller_accounts, settings, user};
use serde_json::{Map, Value};

use super::json_truthy;
use super::logging::{EVENT_LOW_BALANCE, ResellerLog, runway_line, send_reseller_log};
use super::notify::notify_user;
use super::runway::{estimate_runway, format_runway};
use crate::{Ctx, LogText};

const BILLABLE_MODES: [&str; 2] = ["hourly", "usage"];
const NOTIFIED_KEY: &str = "low_balance_notified";
const DEFAULT_THRESHOLD_HOURS: i64 = 6;

fn group_by_user(accounts: &[ResellerAccount]) -> Vec<(i64, Vec<ResellerAccount>)> {
    let mut grouped: Vec<(i64, Vec<ResellerAccount>)> = Vec::new();
    for account in accounts {
        match grouped
            .iter_mut()
            .find(|(telegram_id, _)| *telegram_id == account.telegram_id)
        {
            Some((_, group)) => group.push(account.clone()),
            None => grouped.push((account.telegram_id, vec![account.clone()])),
        }
    }
    grouped
}

fn is_notified(account: &ResellerAccount) -> bool {
    let state = reseller_accounts::load_billing_state(account.billing_state.as_deref());
    json_truthy(state.get(NOTIFIED_KEY))
}

pub async fn run_reseller_low_balance_warning(ctx: &Ctx) -> anyhow::Result<()> {
    let started = Instant::now();
    tracing::debug!("[JOB] reseller_low_balance_warning started");

    let settings = settings::get_settings(&ctx.app.db).await;
    let Some(settings) = settings.filter(|s| s.flag("reseller_sale_mode")) else {
        tracing::debug!("[JOB] reseller_low_balance_warning skipped (reseller_sale_mode off)");
        return Ok(());
    };

    let accounts = reseller_accounts::get_billable_accounts(&ctx.app.db, &BILLABLE_MODES).await;
    if accounts.is_empty() {
        return Ok(());
    }

    let threshold_hours = settings
        .get_i64("reseller_low_balance_hours")
        .filter(|hours| *hours != 0)
        .unwrap_or(DEFAULT_THRESHOLD_HOURS)
        .max(1);
    let mut warned = 0u64;
    let mut cleared = 0u64;

    for (telegram_id, user_accounts) in group_by_user(&accounts) {
        let balance = user::read_user(&ctx.app.db, telegram_id)
            .await?
            .and_then(|row| row.amount)
            .unwrap_or(0);
        let already_notified = user_accounts.iter().any(is_notified);

        let runway = estimate_runway(ctx, balance, &user_accounts).await;
        match runway.hours_left {
            Some(hours_left) if hours_left < threshold_hours as f64 => {
                if already_notified {
                    continue;
                }
                let usernames = user_accounts
                    .iter()
                    .map(|account| format!("`{}`", account.username))
                    .collect::<Vec<_>>()
                    .join(fa("common.list_separator"));
                let text = fa_with(
                    "reseller_notice.low_balance",
                    &[
                        ("balance", &fmt_int_commas(balance)),
                        ("runway", &format_runway(runway.hours_left)),
                        ("accounts", &usernames),
                    ],
                );
                if !notify_user(ctx, telegram_id, &text, "reseller low-balance").await {
                    continue;
                }
                warned += 1;
                let mut updates = Map::new();
                updates.insert(NOTIFIED_KEY.into(), Value::Bool(true));
                for account in &user_accounts {
                    reseller_accounts::patch_billing_state(
                        &ctx.app.db,
                        account.code,
                        Some(&updates),
                        &[],
                        vec![],
                    )
                    .await;
                }

                let names = user_accounts
                    .iter()
                    .map(|account| account.username.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut data = Map::new();
                data.insert("balance".into(), Value::from(balance));
                data.insert(
                    "burn_per_hour".into(),
                    Value::from(py_round(runway.burn_per_hour)),
                );
                data.insert("hours_left".into(), Value::from(py_round_ndigits(hours_left, 1)));
                data.insert(
                    "accounts".into(),
                    Value::from(
                        user_accounts
                            .iter()
                            .map(|account| account.code)
                            .collect::<Vec<_>>(),
                    ),
                );
                send_reseller_log(
                    ctx,
                    ResellerLog {
                        title: "admin_logs.reseller_low_balance",
                        extra_lines: vec![
                            LogText::t("admin_logs.reseller_user", &[("user_id", &telegram_id)]),
                            LogText::t(
                                "admin_logs.reseller_balance",
                                &[("balance", &fmt_int_commas(balance))],
                            ),
                            runway_line(runway.hours_left),
                            LogText::t("admin_logs.reseller_accounts", &[("names", &names)]),
                        ],
                        event: Some(EVENT_LOW_BALANCE),
                        telegram_id: Some(telegram_id),
                        data: Some(data),
                        ..ResellerLog::default()
                    },
                )
                .await?;
            }
            _ if already_notified => {
                cleared += 1;
                for account in user_accounts.iter().filter(|a| is_notified(a)) {
                    reseller_accounts::patch_billing_state(
                        &ctx.app.db,
                        account.code,
                        None,
                        &[NOTIFIED_KEY],
                        vec![],
                    )
                    .await;
                }
            }
            _ => {}
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    tracing::info!(
        "[JOB] reseller_low_balance_warning | duration={elapsed:.2}s, accounts={}, warned={warned}, cleared={cleared}",
        accounts.len()
    );
    Ok(())
}
