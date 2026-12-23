use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::models::{ResellerAccount, ResellerPlan};
use pgb_domain::pyfmt::py_round;
use pgb_panel::PanelResult;

use super::pricing::resolve_live_unit_price;
use crate::Ctx;
use crate::panels::Panel;
use crate::panels::admins::get_reseller_admin;

pub fn usage_delta(used_traffic: i64, baseline: Option<i64>) -> i64 {
    let last_used = baseline.unwrap_or(0);
    if used_traffic < last_used {
        return used_traffic.max(0);
    }
    used_traffic - last_used
}

pub fn usage_charge(delta_bytes: i64, rate: f64) -> i64 {
    py_round(delta_bytes as f64 / gigabytes_to_bytes(1.0) as f64 * rate)
}

pub async fn pending_usage_charge(
    ctx: &Ctx,
    account: &ResellerAccount,
    panel: &mut Panel,
    plan: Option<&ResellerPlan>,
) -> PanelResult<Option<i64>> {
    let Some(admin) = get_reseller_admin(ctx, panel, account.panel_admin_id).await? else {
        return Ok(None);
    };
    let delta = usage_delta(admin.used_traffic.unwrap_or(0), account.billed_traffic);
    Ok(Some(usage_charge(delta, resolve_live_unit_price(plan))))
}
