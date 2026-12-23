use pgb_core::time::now_secs;
use pgb_domain::crypto::decrypt_data;
use pgb_domain::models::{ResellerAccount, ResellerPlan};
use pgb_domain::repo::{
    reseller_accounts, reseller_billing_snapshots, secrets, settings as settings_repo, user as user_repo,
};
use pgb_panel::models::AdminDetails;
use pgb_services::Ctx;
use pgb_services::panels::admins::get_reseller_admin;
use pgb_services::panels::load_panel;
use pgb_services::reseller::accounts::grace_seconds;
use pgb_services::reseller::manage::account_plan;
use pgb_services::reseller::plan_rules::PAYG_MODES;

use super::panel_settings::panel_login_url;

pub struct AccountLiveInfo {
    pub plan: Option<ResellerPlan>,
    pub login_url: String,
    pub used_traffic: i64,
    pub data_limit: i64,
    pub total_users: i64,
    pub admin_status: String,
    pub balance: Option<i64>,
    pub billed_total: Option<i64>,
    pub grace_days_left: Option<i64>,
}

pub async fn load_account_live_info(ctx: &Ctx, account: &ResellerAccount) -> anyhow::Result<AccountLiveInfo> {
    let db = &ctx.app.db;
    let mut panel = load_panel(ctx, account.panel_code).await?;
    let plan = account_plan(ctx, account).await;
    let admin: Option<AdminDetails> = match panel.as_mut() {
        Some(panel) => get_reseller_admin(ctx, panel, account.panel_admin_id).await?,
        None => None,
    };
    let stored_limit = account.data_limit.unwrap_or(0);
    let (used, data_limit) = match &admin {
        Some(admin) => (
            admin.used_traffic.unwrap_or(0),
            admin
                .data_limit
                .filter(|limit| *limit != 0)
                .unwrap_or(stored_limit),
        ),
        None => (0, stored_limit),
    };

    let mut grace_days_left = None;
    if let Some(expiration) = account.expiration_time.filter(|v| *v != 0)
        && account.status == "expired"
    {
        let settings = settings_repo::get_settings(db).await;
        let grace = grace_seconds(settings.as_deref());
        let left = (expiration + grace - now_secs()).max(0);
        grace_days_left = Some(if left != 0 { (left / 86400).max(1) } else { 0 });
    }

    let (mut balance, mut billed_total) = (None, None);
    if PAYG_MODES.contains(&account.pricing_mode.as_str()) {
        let user = user_repo::read_user(db, account.telegram_id).await?;
        balance = Some(user.and_then(|user| user.amount).unwrap_or(0));
        let state = reseller_accounts::load_billing_state(account.billing_state.as_deref());
        let stored_total = state
            .get("total_billed")
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_f64().map(|f| f.trunc() as i64))
            })
            .unwrap_or(0);
        let (_, snapshot_total) = reseller_billing_snapshots::get_usage_totals(db, account.code).await;
        billed_total = Some(stored_total.max(snapshot_total));
    }

    Ok(AccountLiveInfo {
        login_url: panel
            .as_ref()
            .map_or_else(|| "—".to_string(), |panel| panel_login_url(&panel.row)),
        used_traffic: used,
        data_limit,
        total_users: admin.as_ref().and_then(|a| a.total_users).unwrap_or(0),
        admin_status: admin
            .as_ref()
            .and_then(|a| a.status.as_ref())
            .map_or_else(|| account.status.clone(), |s| s.as_str().to_string()),
        plan,
        balance,
        billed_total,
        grace_days_left,
    })
}

pub fn reveal_password(account: &ResellerAccount) -> anyhow::Result<String> {
    let key = secrets::get_crypto_key()?;
    Ok(decrypt_data(&account.password_encrypted, &key)?)
}

pub fn delete_confirmation_matches(account: &ResellerAccount, typed: &str) -> bool {
    let expected = account.username.trim();
    !expected.is_empty() && typed.trim().to_lowercase() == expected.to_lowercase()
}
