use pgb_domain::models::ResellerAccount;
use pgb_domain::repo::reseller_billing_snapshots;

use crate::Ctx;
use crate::panels::admins::purge_reseller_admin;
use crate::panels::load_panel;

async fn drop_billing_history(ctx: &Ctx, account_code: i64) {
    reseller_billing_snapshots::delete_snapshots_for_account(&ctx.app.db, account_code).await;
}

pub async fn purge_reseller_from_panel(ctx: &Ctx, account: &ResellerAccount) -> anyhow::Result<(i64, bool)> {
    let Some(mut panel) = load_panel(ctx, account.panel_code).await? else {
        drop_billing_history(ctx, account.code).await;
        return Ok((0, true));
    };
    let (deleted_users, admin_removed) = purge_reseller_admin(ctx, &mut panel, account).await;
    if admin_removed {
        drop_billing_history(ctx, account.code).await;
    }
    Ok((deleted_users, admin_removed))
}
