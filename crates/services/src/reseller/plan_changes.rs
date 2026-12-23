use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_core::send_queue::Outgoing;
use pgb_domain::models::{ResellerAccount, ResellerPlan};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{reseller_accounts, reseller_events};
use serde_json::{Map, Value};

use super::logging::{ActorRole, EVENT_PRICE_CHANGE, ResellerLog, send_reseller_log};
use super::plan_validation::LIVE_RATE_MODES;
use crate::{Ctx, LogText};

fn rate_unit(mode: &str) -> &'static str {
    if mode == "hourly" {
        "admin_logs.reseller_unit_hour"
    } else {
        "admin_logs.reseller_unit_gigabyte"
    }
}

fn rate_line(key: &str, rate: i64, unit_key: &str) -> LogText {
    let render = |lang: &str| {
        let unit = I18n::global().t(unit_key, Some(lang), &[]);
        I18n::global().t(
            key,
            Some(lang),
            &[("rate", &fmt_int_commas(rate)), ("unit", &unit)],
        )
    };
    LogText::new(render(DEFAULT_LANGUAGE), render("en"))
}

pub async fn notify_plan_rate_change(
    ctx: &Ctx,
    plan: &ResellerPlan,
    old_rate: f64,
    new_rate: f64,
    actor_id: i64,
) -> anyhow::Result<i64> {
    let (old_int, new_int) = (old_rate.trunc() as i64, new_rate.trunc() as i64);
    if !LIVE_RATE_MODES.contains(&plan.pricing_mode.as_str()) || old_int == new_int {
        return Ok(0);
    }
    let accounts: Vec<ResellerAccount> = reseller_accounts::get_accounts_by_plan(&ctx.app.db, plan.id)
        .await
        .into_iter()
        .filter(|account| account.status != "expired" && account.pricing_mode == plan.pricing_mode)
        .collect();
    if accounts.is_empty() {
        return Ok(0);
    }

    let unit_key = rate_unit(&plan.pricing_mode);
    let unit = fa(unit_key);
    let (direction, title, log_title) = if new_rate > old_rate {
        (
            fa("reseller_notice.rate_raised"),
            fa("admin_logs.reseller_rate_raised"),
            "admin_logs.reseller_rate_raised_log",
        )
    } else {
        (
            fa("reseller_notice.rate_lowered"),
            fa("admin_logs.reseller_rate_lowered"),
            "admin_logs.reseller_rate_lowered_log",
        )
    };
    let mut data = Map::new();
    data.insert("plan_id".into(), Value::from(plan.id));
    data.insert("old_rate".into(), Value::from(old_int));
    data.insert("new_rate".into(), Value::from(new_int));
    let mut by_user: Vec<(i64, Vec<&ResellerAccount>)> = Vec::new();
    for account in &accounts {
        match by_user.iter_mut().find(|(id, _)| *id == account.telegram_id) {
            Some((_, group)) => group.push(account),
            None => by_user.push((account.telegram_id, vec![account])),
        }
        reseller_events::add_event(
            &ctx.app.db,
            EVENT_PRICE_CHANGE,
            title,
            Some(account.code),
            Some(account.telegram_id),
            Some(actor_id),
            Some(ActorRole::Admin.stored()),
            Some(&data),
            "panel",
        )
        .await;
    }

    let mut notified = 0;
    for (telegram_id, user_accounts) in by_user {
        let usernames = user_accounts
            .iter()
            .map(|account| format!("`{}`", account.username))
            .collect::<Vec<_>>()
            .join(fa("common.list_separator"));
        let text = fa_with(
            "reseller_notice.rate_changed",
            &[
                ("direction", &direction),
                ("accounts", &usernames),
                ("old_rate", &fmt_int_commas(old_int)),
                ("unit", &unit),
                ("new_rate", &fmt_int_commas(new_int)),
            ],
        );
        if ctx.enqueue_user(telegram_id, Outgoing::markdown(text)).await {
            notified += 1;
        }
    }

    send_reseller_log(
        ctx,
        ResellerLog {
            title: log_title,
            title_values: &[("plan_id", &plan.id)],
            actor_id: Some(actor_id),
            actor_role: Some(ActorRole::Admin),
            extra_lines: vec![
                rate_line("admin_logs.reseller_old_rate", old_int, unit_key),
                rate_line("admin_logs.reseller_new_rate", new_int, unit_key),
                LogText::t(
                    "admin_logs.reseller_linked_accounts",
                    &[("count", &accounts.len())],
                ),
                LogText::t("admin_logs.reseller_notified_users", &[("count", &notified)]),
            ],
            ..ResellerLog::default()
        },
    )
    .await?;
    Ok(notified)
}
