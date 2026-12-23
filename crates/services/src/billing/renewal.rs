use std::future::Future;
use std::str::FromStr;
use std::time::Duration;

use pgb_core::i18n::fa;
use pgb_core::time::now_secs;
use pgb_domain::db::SqlValue;
use pgb_domain::format::conversions::{gigabytes_to_bytes, plan_duration_to_expire};
use pgb_domain::format::{PyNum, format_size};
use pgb_domain::models::{Panels, Plan, Service};
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{services, user as user_repo};
use pgb_panel::models::{DataLimitResetStrategy, UserModify, UserResponse};
use pgb_panel::{PanelClient, PanelResult};

use super::panel_tools::{
    panel_client, panel_renew_time_add_mode, panel_renew_volume_remaining_mode, require_panel_userid,
};
use super::refund::give_back;
use crate::Ctx;

const DAY_SECONDS: i64 = 86_400;

#[derive(Debug, thiserror::Error)]
#[error("the wallet does not cover the renewal")]
pub struct PaidRenewalError;

#[derive(Debug, Clone, Copy, Default)]
pub struct PanelUsage {
    pub data_limit: Option<i64>,
    pub used_traffic: Option<i64>,
    pub expire: Option<i64>,
}

impl From<&UserResponse> for PanelUsage {
    fn from(user: &UserResponse) -> Self {
        Self {
            data_limit: user.data_limit,
            used_traffic: Some(user.used_traffic),
            expire: user.expire.map(|value| value.timestamp()),
        }
    }
}

pub fn is_fair_usage_plan(plan: &Plan) -> bool {
    plan.plan_type == "fair_usage" || plan.plan_type == "fair"
}

pub fn remaining_volume_bytes(usage: &PanelUsage) -> i64 {
    (usage.data_limit.unwrap_or(0) - usage.used_traffic.unwrap_or(0)).max(0)
}

pub fn compute_renewal_data_limit_bytes(panel: &Panels, usage: &PanelUsage, plan: &Plan) -> (i64, bool) {
    let purchased = gigabytes_to_bytes(plan.storage);
    if is_fair_usage_plan(plan) {
        return (purchased, true);
    }
    let keep_remaining = panel_renew_volume_remaining_mode(panel);
    if purchased <= 0 {
        return (0, keep_remaining);
    }
    // 0 is unlimited, so there is no volume to add to.
    let Some(current) = usage.data_limit.filter(|limit| *limit > 0) else {
        return (purchased, true);
    };
    if keep_remaining {
        return (remaining_volume_bytes(usage) + purchased, true);
    }
    (current + purchased, false)
}

pub fn volume_text(bytes: i64, decimal_places: usize) -> String {
    if bytes <= 0 {
        return fa("format.unlimited").to_string();
    }
    format_size(Some(PyNum::Int(bytes)), decimal_places)
}

pub fn compute_renewal_expire(panel: &Panels, current: Option<i64>, plan: &Plan) -> Option<i64> {
    let from_now = plan_duration_to_expire(plan.duration)?;
    let now = now_secs();
    match current {
        Some(expire) if expire > now && panel_renew_time_add_mode(panel) => Some(expire + (from_now - now)),
        _ => Some(from_now),
    }
}

pub fn days_left(expire: Option<i64>, plan_days: i64) -> i64 {
    match expire {
        Some(expire) if expire != 0 => {
            ((expire - now_secs() + DAY_SECONDS / 2).div_euclid(DAY_SECONDS)).max(0)
        }
        _ => plan_days,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Renewed {
    pub data_limit: i64,
    pub expire: Option<i64>,
}

impl Renewed {
    pub fn is_on_panel(&self, user: &UserResponse) -> bool {
        user.data_limit.unwrap_or(0) == self.data_limit
            && user.expire.map_or(0, |value| value.timestamp()) == self.expire.unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PaidRenewal {
    pub data_limit: i64,
    pub expire: Option<i64>,
    pub balance: i64,
}

fn renewal_reset_strategy(plan: &Plan) -> DataLimitResetStrategy {
    if is_fair_usage_plan(plan) && !plan.data_limit_reset_strategy.is_empty() {
        return DataLimitResetStrategy::from_str(&plan.data_limit_reset_strategy)
            .unwrap_or(DataLimitResetStrategy::NoReset);
    }
    DataLimitResetStrategy::NoReset
}

pub async fn fetch_panel_user(client: &PanelClient, service: &Service) -> anyhow::Result<UserResponse> {
    Ok(client.get_user_by_id(require_panel_userid(service)?).await?)
}

fn renewal_target(panel: &Panels, usage: &PanelUsage, plan: &Plan) -> (Renewed, bool) {
    let (data_limit, reset_usage) = compute_renewal_data_limit_bytes(panel, usage, plan);
    let expire = compute_renewal_expire(panel, usage.expire, plan);
    (Renewed { data_limit, expire }, reset_usage)
}

pub async fn apply_panel_user_renewal(
    client: &PanelClient,
    panel: &Panels,
    panel_userid: i64,
    usage: &PanelUsage,
    plan: &Plan,
) -> anyhow::Result<Renewed> {
    let (renewed, reset_usage) = renewal_target(panel, usage, plan);
    apply_target(client, panel_userid, plan, &renewed, reset_usage).await?;
    Ok(renewed)
}

async fn apply_target(
    client: &PanelClient,
    panel_userid: i64,
    plan: &Plan,
    renewed: &Renewed,
    reset_usage: bool,
) -> anyhow::Result<()> {
    // Usage is reset before the limit, or the panel may fire a volume-exhausted webhook.
    if reset_usage {
        client.reset_user_data_usage_by_id(panel_userid).await?;
    }
    let modify = UserModify {
        data_limit: Some(renewed.data_limit),
        // The panel keeps the old expiry when the field is missing; 0 removes it.
        expire: Some(renewed.expire.unwrap_or(0).into()),
        data_limit_reset_strategy: Some(renewal_reset_strategy(plan)),
        hwid_limit: Some(plan.ip_limit.max(0)),
        ..UserModify::default()
    };
    modify_confirmed(client, panel_userid, &modify, |user| renewed.is_on_panel(user)).await?;
    Ok(())
}

// A panel whose answer was lost may have applied the change, so its user is read back.
pub(crate) async fn modify_confirmed(
    client: &PanelClient,
    panel_userid: i64,
    modify: &UserModify,
    is_applied: impl Fn(&UserResponse) -> bool,
) -> PanelResult<()> {
    let err = match client.modify_user_by_id(panel_userid, modify).await {
        Ok(_) => return Ok(()),
        Err(err) if err.status().is_some() => return Err(err),
        Err(err) => err,
    };
    match client.get_user_by_id(panel_userid).await {
        Ok(user) if is_applied(&user) => {
            tracing::warn!("panel user {panel_userid} was changed although the call failed: {err}");
            Ok(())
        }
        _ => Err(err),
    }
}

pub(crate) async fn save_with_retry<F, Fut>(mut write: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    for attempt in 1..=3u64 {
        if write().await {
            return true;
        }
        if attempt < 3 {
            tokio::time::sleep(Duration::from_millis(300 * attempt)).await;
        }
    }
    false
}

pub async fn execute_paid_service_renewal(
    ctx: &Ctx,
    service: &Service,
    panel: &Panels,
    plan: &Plan,
    price: i64,
    usage: &PanelUsage,
) -> anyhow::Result<PaidRenewal> {
    let db = &ctx.app.db;
    let user_id = service
        .id
        .ok_or_else(|| anyhow::anyhow!("service {} has no owner", service.code))?;
    let client = panel_client(panel);
    let panel_userid = require_panel_userid(service)?;

    let change = Change::new(Reason::Renew).about("service", &service.username);
    let (renewed, reset_usage) = renewal_target(panel, usage, plan);
    let Some(balance) = user_repo::debit_money_if_sufficient(db, user_id, price, &change).await? else {
        return Err(PaidRenewalError.into());
    };

    if let Err(err) = apply_target(&client, panel_userid, plan, &renewed, reset_usage).await {
        let refunded = give_back(ctx, user_id, price, &change, None).await;
        tracing::warn!(
            "Paid renewal rolled back balance service={} user={user_id} refund_balance={refunded:?} error={err}",
            service.code
        );
        return Err(err);
    }
    if !save_renewal(ctx, service.code, &renewed, plan.ip_limit).await {
        tracing::error!(
            "user={user_id} paid {price} for the unsaved renewal of service {} ({}), fix the row by hand",
            service.code,
            service.username
        );
    }
    Ok(PaidRenewal {
        data_limit: renewed.data_limit,
        expire: renewed.expire,
        balance,
    })
}

// The panel already has the renewal, so a failed save is repeated and never refunded.
pub async fn save_renewal(ctx: &Ctx, service_code: i64, renewed: &Renewed, ip_limit: i64) -> bool {
    let values: Vec<(&str, SqlValue)> = vec![
        ("package_size", renewed.data_limit.into()),
        ("expiration_time", renewed.expire.into()),
        ("period_start", now_secs().into()),
        ("warning", 0i64.into()),
        ("warning_time", 0i64.into()),
        ("low_volume_notified", false.into()),
        ("expire_notified", false.into()),
        ("ip_limit", ip_limit.into()),
    ];
    let saved = save_with_retry(|| async {
        let (saved, message) = services::update_service(&ctx.app.db, service_code, values.clone()).await;
        if !saved {
            tracing::warn!("saving the renewal of service {service_code} failed: {message}");
        }
        saved
    })
    .await;
    if !saved {
        tracing::error!(
            "Renewal of service {service_code} is paid and applied on the panel but was not saved: package_size={} expiration_time={:?}",
            renewed.data_limit,
            renewed.expire
        );
    }
    saved
}
