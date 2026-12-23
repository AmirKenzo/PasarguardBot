use pgb_core::i18n::{DEFAULT_LANGUAGE, fa, fa_with};
use pgb_domain::models::ResellerAccount;
use serde_json::{Map, Value};

use super::logging::{
    EVENT_USAGE_CAP_HIT, ResellerLog, new_cap_line, reason_line, send_reseller_log, size_line,
};
use super::manage::save_account;
use super::notify::notify_user;
use crate::Ctx;
use crate::panels::Panel;
use crate::panels::admins::suspend_reseller_admin;

pub const USAGE_CAPPED_STATUS: &str = "usage_capped";

pub struct CapNotice<'a> {
    pub text: String,
    pub context: &'a str,
}

pub async fn apply_usage_cap_suspend(
    ctx: &Ctx,
    account: &mut ResellerAccount,
    panel: &mut Panel,
    reason: impl Fn(&str) -> String + Send + Sync,
    notice: Option<CapNotice<'_>>,
) -> anyhow::Result<bool> {
    if account.status == USAGE_CAPPED_STATUS {
        return Ok(true);
    }
    if matches!(account.status.as_str(), "expired" | "admin_paused") {
        return Ok(false);
    }
    if let Err(err) = suspend_reseller_admin(ctx, panel, account.panel_admin_id).await {
        tracing::error!("usage-cap suspend failed code={}: {err}", account.code);
        return Ok(false);
    }

    let values = vec![("status", USAGE_CAPPED_STATUS.into())];
    if !save_account(ctx, account.code, "Usage cap suspension", values).await {
        // The panel is already suspended; the next billing run repeats this step.
        return Ok(false);
    }
    account.status = USAGE_CAPPED_STATUS.to_string();
    if let Some(notice) = notice {
        notify_user(ctx, account.telegram_id, &notice.text, notice.context).await;
    }

    let mut data = Map::new();
    data.insert("reason".into(), Value::from(reason(DEFAULT_LANGUAGE)));
    data.insert("cap_bytes".into(), Value::from(account.usage_cap_bytes));
    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_capped",
            account: Some(account),
            extra_lines: vec![reason_line(&reason)],
            event: Some(EVENT_USAGE_CAP_HIT),
            data: Some(data),
            ..ResellerLog::default()
        },
    )
    .await?;
    Ok(true)
}

pub async fn set_reseller_usage_cap(
    ctx: &Ctx,
    account: &mut ResellerAccount,
    gigabytes: Option<f64>,
    actor_id: Option<i64>,
) -> anyhow::Result<(bool, String)> {
    use pgb_domain::format::conversions::gigabytes_to_bytes;
    use pgb_domain::format::{PyNum, format_size};

    use super::logging::EVENT_USAGE_CAP_SET;
    use crate::panels::admins::{activate_reseller_admin, get_reseller_admin};

    if account.pricing_mode != "usage" {
        return Ok((false, fa("reseller_account.cap_usage_plan_only").into()));
    }
    if gigabytes.is_some_and(|gb| gb < 0.0) {
        return Ok((false, fa("reseller_account.bad_value").into()));
    }
    let cap_bytes = gigabytes.filter(|gb| *gb > 0.0).map(gigabytes_to_bytes);
    let Some(mut panel) = crate::panels::load_panel(ctx, account.panel_code).await? else {
        return Ok((false, fa("manage_user.panel_not_found").into()));
    };
    let used = get_reseller_admin(ctx, &mut panel, account.panel_admin_id)
        .await?
        .and_then(|admin| admin.used_traffic)
        .unwrap_or(0);

    let mut status = None;
    let (mut reactivated, mut capped_now) = (false, false);
    if account.status == USAGE_CAPPED_STATUS {
        if cap_bytes.is_none_or(|cap| used < cap) {
            if let Err(err) = activate_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
                tracing::error!("usage-cap reactivate failed code={}: {err}", account.code);
                return Ok((false, fa("reseller_account.reactivate_failed").into()));
            }
            status = Some("active");
            reactivated = true;
        }
    } else if account.status == "active"
        && let Some(cap) = cap_bytes
        && used >= cap
    {
        if let Err(err) = suspend_reseller_admin(ctx, &mut panel, account.panel_admin_id).await {
            tracing::error!("usage-cap immediate suspend failed code={}: {err}", account.code);
            return Ok((false, fa("reseller_account.cap_failed").into()));
        }
        status = Some(USAGE_CAPPED_STATUS);
        capped_now = true;
    }

    let mut updates: Vec<(&str, pgb_domain::db::SqlValue)> = vec![("usage_cap_bytes", cap_bytes.into())];
    if let Some(status) = status {
        updates.push(("status", status.into()));
    }
    if !save_account(ctx, account.code, "Usage cap", updates).await {
        let message = if reactivated {
            fa("reseller_account.reactivate_failed")
        } else {
            fa("reseller_account.cap_failed")
        };
        return Ok((false, message.into()));
    }
    account.usage_cap_bytes = cap_bytes;
    if let Some(status) = status {
        account.status = status.to_string();
    }

    let size = |bytes: i64| format_size(Some(PyNum::Int(bytes)), 0);
    let (message, title) = match cap_bytes {
        None => {
            let mut message = fa("reseller_account.cap_removed").to_string();
            if reactivated {
                message.push_str(fa("reseller_account.resumed_suffix"));
            }
            (message, "admin_logs.reseller_cap_removed")
        }
        Some(cap) => {
            let mut message = fa_with("reseller_account.cap_set", &[("size", &size(cap))]);
            if capped_now {
                message.push_str(fa("reseller_account.cap_reached_suffix"));
            } else if reactivated {
                message.push_str(fa("reseller_account.resumed_suffix"));
            }
            (message, "admin_logs.reseller_cap_set")
        }
    };

    let mut data = Map::new();
    data.insert("used_bytes".into(), Value::from(used));
    data.insert("cap_bytes".into(), Value::from(cap_bytes));
    data.insert("reactivated".into(), Value::from(reactivated));
    data.insert("capped_now".into(), Value::from(capped_now));
    send_reseller_log(
        ctx,
        ResellerLog {
            title,
            account: Some(account),
            actor_id,
            extra_lines: vec![
                size_line("admin_logs.reseller_usage", used),
                new_cap_line(cap_bytes),
            ],
            event: Some(EVENT_USAGE_CAP_SET),
            data: Some(data),
            ..ResellerLog::default()
        },
    )
    .await?;
    Ok((true, message))
}
