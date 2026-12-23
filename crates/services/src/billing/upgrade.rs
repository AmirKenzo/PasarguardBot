use pgb_core::i18n::fa;
use pgb_core::time::now_secs;
use pgb_domain::db::SqlValue;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::services;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_panel::models::{UserModify, UserResponse};

use super::panel_tools::{panel_client, require_panel_userid};
use super::renewal::{fetch_panel_user, modify_confirmed, save_with_retry};
use crate::Ctx;
use crate::users::locks::with_service_lock;
use crate::webapp::{charge_then_apply, user_error};

const DAY_SECONDS: i64 = 86_400;

pub struct Upgrade<'a> {
    pub user_id: i64,
    pub service: &'a Service,
    pub panel: &'a Panels,
    pub price: i64,
}

/// The new value on the panel and the wallet balance; `None` when the wallet is short.
pub type Upgraded = Option<(i64, i64)>;

pub async fn extend_time(ctx: &Ctx, upgrade: Upgrade<'_>, days: i64) -> anyhow::Result<Upgraded> {
    one_at_a_time(ctx, upgrade.service.code, async {
        let user = fetch_panel_user(&panel_client(upgrade.panel), upgrade.service).await?;
        let Some(current) = expiry(&user) else {
            return Err(user_error(fa("bot_reseller_users.time_unlimited")));
        };
        let expire = current.max(now_secs()) + days * DAY_SECONDS;
        let modify = UserModify {
            expire: Some(expire.into()),
            ..UserModify::default()
        };
        let columns = vec![
            ("expiration_time", expire.into()),
            ("warning", 0i64.into()),
            ("warning_time", 0i64.into()),
            ("expire_notified", false.into()),
        ];
        let on_panel = |user: &UserResponse| expiry(user) == Some(expire);
        let balance = charge_and_change(ctx, &upgrade, Reason::ExtraTime, modify, on_panel, columns).await?;
        Ok(balance.map(|balance| (expire, balance)))
    })
    .await
}

pub async fn add_volume(ctx: &Ctx, upgrade: Upgrade<'_>, added_bytes: i64) -> anyhow::Result<Upgraded> {
    one_at_a_time(ctx, upgrade.service.code, async {
        let user = fetch_panel_user(&panel_client(upgrade.panel), upgrade.service).await?;
        let Some(current) = user.data_limit.filter(|limit| *limit > 0) else {
            return Err(user_error(fa("bot_reseller_users.volume_unlimited")));
        };
        let limit = current + added_bytes;
        let modify = UserModify {
            data_limit: Some(limit),
            ..UserModify::default()
        };
        let columns = vec![
            ("package_size", limit.into()),
            ("low_volume_notified", false.into()),
        ];
        let on_panel = |user: &UserResponse| user.data_limit == Some(limit);
        let balance =
            charge_and_change(ctx, &upgrade, Reason::ExtraVolume, modify, on_panel, columns).await?;
        Ok(balance.map(|balance| (limit, balance)))
    })
    .await
}

fn expiry(user: &UserResponse) -> Option<i64> {
    user.expire.map(|at| at.timestamp()).filter(|at| *at > 0)
}

async fn one_at_a_time(
    ctx: &Ctx,
    service_code: i64,
    change: impl Future<Output = anyhow::Result<Upgraded>>,
) -> anyhow::Result<Upgraded> {
    with_service_lock(ctx, service_code, change)
        .await
        .unwrap_or_else(|| Err(user_error(fa("api_common.previous_request_running"))))
}

async fn charge_and_change(
    ctx: &Ctx,
    upgrade: &Upgrade<'_>,
    reason: Reason,
    modify: UserModify,
    on_panel: impl Fn(&UserResponse) -> bool,
    columns: Vec<(&str, SqlValue)>,
) -> anyhow::Result<Option<i64>> {
    let (service, price) = (upgrade.service, upgrade.price);
    let panel_userid = require_panel_userid(service)?;
    let client = panel_client(upgrade.panel);
    let change = Change::new(reason).about("service", &service.username);
    let charged = charge_then_apply(ctx, upgrade.user_id, price, change, || async {
        modify_confirmed(&client, panel_userid, &modify, on_panel).await?;
        anyhow::Ok(())
    })
    .await?;
    let Some(((), balance)) = charged else {
        return Ok(None);
    };
    let saved = save_with_retry(|| async {
        services::update_service(&ctx.app.db, service.code, columns.clone())
            .await
            .0
    })
    .await;
    if !saved {
        tracing::error!(
            "user={} paid {price} for a change of service {} that is on the panel but was not saved: {columns:?}",
            upgrade.user_id,
            service.code
        );
    }
    Ok(Some(balance))
}
