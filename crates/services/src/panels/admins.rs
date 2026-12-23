use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use pgb_domain::models::ResellerAccount;
use pgb_panel::client::GetAdminsParams;
use pgb_panel::models::{AdminAccountStatus, AdminDetails, AdminModify, AdminStatus, AnyPayload};
use pgb_panel::{PanelError, PanelResult};
use regex::Regex;

use super::auth::{Panel, with_auth_retry};
use crate::Ctx;
use crate::pyval::py_str;

pub async fn find_admin_by_username(
    ctx: &Ctx,
    panel: &mut Panel,
    username: &str,
) -> PanelResult<Option<AdminDetails>> {
    let username = pgb_panel::encoding::py_strip(username).to_string();
    if username.is_empty() {
        return Ok(None);
    }
    let wanted = username.to_lowercase();
    with_auth_retry(ctx, panel, |client| {
        let params = GetAdminsParams {
            usernames: Some(vec![username.clone()]),
            limit: Some(10),
            ..GetAdminsParams::default()
        };
        let wanted = wanted.clone();
        async move {
            let resp = client.pasarguard()?.get_admins(&params).await?;
            Ok(resp
                .admins
                .into_iter()
                .find(|admin| admin.username.to_lowercase() == wanted))
        }
    })
    .await
}

pub async fn get_reseller_admin(
    ctx: &Ctx,
    panel: &mut Panel,
    admin_id: Option<i64>,
) -> PanelResult<Option<AdminDetails>> {
    let Some(admin_id) = admin_id.filter(|id| *id != 0) else {
        return Ok(None);
    };
    with_auth_retry(ctx, panel, |client| async move {
        let params = GetAdminsParams {
            ids: Some(vec![admin_id]),
            limit: Some(1),
            ..GetAdminsParams::default()
        };
        let resp = client.pasarguard()?.get_admins(&params).await?;
        Ok(resp.admins.into_iter().find(|admin| admin.id == Some(admin_id)))
    })
    .await
}

pub async fn get_reseller_admins_by_id(
    ctx: &Ctx,
    panel: &mut Panel,
    admin_ids: impl IntoIterator<Item = Option<i64>>,
) -> PanelResult<HashMap<i64, AdminDetails>> {
    let ids: Vec<i64> = admin_ids
        .into_iter()
        .flatten()
        .filter(|id| *id != 0)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    with_auth_retry(ctx, panel, |client| {
        let params = GetAdminsParams {
            limit: Some(ids.len() as i64),
            ids: Some(ids.clone()),
            ..GetAdminsParams::default()
        };
        async move {
            let resp = client.pasarguard()?.get_admins(&params).await?;
            let mut found = HashMap::new();
            for admin in resp.admins {
                if let Some(id) = admin.id.filter(|id| *id != 0) {
                    found.insert(id, admin);
                }
            }
            Ok(found)
        }
    })
    .await
}

fn missing_admin_id(panel: &Panel) -> PanelError {
    PanelError::InvalidUrl(format!("{}/api/admin/by-id/None", panel.base_url()))
}

pub async fn modify_reseller_admin(
    ctx: &Ctx,
    panel: &mut Panel,
    admin_id: Option<i64>,
    admin: AdminModify,
) -> PanelResult<()> {
    let Some(admin_id) = admin_id else {
        return Err(missing_admin_id(panel));
    };
    with_auth_retry(ctx, panel, |client| {
        let admin = admin.clone();
        async move {
            client
                .pasarguard()?
                .modify_admin_by_id(admin_id, &admin)
                .await
                .map(drop)
        }
    })
    .await
}

/// A panel whose answer was lost may have applied the change, so its admin is read back.
pub async fn modify_reseller_admin_confirmed(
    ctx: &Ctx,
    panel: &mut Panel,
    admin_id: Option<i64>,
    change: AdminModify,
    is_applied: impl Fn(&AdminDetails) -> bool,
) -> PanelResult<()> {
    let err = match modify_reseller_admin(ctx, panel, admin_id, change).await {
        Err(err) if err.status().is_none() => err,
        result => return result,
    };
    match get_reseller_admin(ctx, panel, admin_id).await {
        Ok(Some(admin)) if is_applied(&admin) => {
            tracing::warn!("panel admin {admin_id:?} was changed although the call failed: {err}");
            Ok(())
        }
        _ => Err(err),
    }
}

pub async fn set_reseller_admin_limit(
    ctx: &Ctx,
    panel: &mut Panel,
    admin_id: Option<i64>,
    data_limit: i64,
) -> PanelResult<()> {
    let change = AdminModify {
        data_limit: Some(data_limit),
        ..AdminModify::default()
    };
    let is_applied = |admin: &AdminDetails| admin.data_limit == Some(data_limit);
    modify_reseller_admin_confirmed(ctx, panel, admin_id, change, is_applied).await
}

fn status_change(status: AdminAccountStatus) -> AdminModify {
    AdminModify {
        status: Some(status),
        ..AdminModify::default()
    }
}

pub async fn suspend_reseller_admin(ctx: &Ctx, panel: &mut Panel, admin_id: Option<i64>) -> PanelResult<()> {
    modify_reseller_admin(ctx, panel, admin_id, status_change(AdminAccountStatus::Disabled)).await
}

pub async fn activate_reseller_admin(ctx: &Ctx, panel: &mut Panel, admin_id: Option<i64>) -> PanelResult<()> {
    let change = status_change(AdminAccountStatus::Active);
    let is_applied = |admin: &AdminDetails| admin.status == Some(AdminStatus::Active);
    modify_reseller_admin_confirmed(ctx, panel, admin_id, change, is_applied).await
}

pub async fn get_reseller_admin_user_count(
    ctx: &Ctx,
    panel: &mut Panel,
    admin_id: Option<i64>,
) -> PanelResult<i64> {
    Ok(get_reseller_admin(ctx, panel, admin_id)
        .await?
        .and_then(|admin| admin.total_users)
        .unwrap_or(0))
}

fn parse_removed_users_count(result: &AnyPayload) -> i64 {
    static REMOVED: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i)done (\d+) users deleted").ok());
    let AnyPayload::Json(body) = result else {
        return 0;
    };
    let detail = body.get("detail").map(py_str).unwrap_or_default();
    REMOVED
        .as_ref()
        .and_then(|pattern| pattern.captures(&detail))
        .and_then(|found| found[1].parse().ok())
        .unwrap_or(0)
}

pub async fn delete_reseller_admin_users(ctx: &Ctx, panel: &mut Panel, admin_id: i64) -> PanelResult<i64> {
    with_auth_retry(ctx, panel, |client| async move {
        client.pasarguard()?.remove_all_users_by_id(admin_id).await
    })
    .await
    .map(|result| parse_removed_users_count(&result))
}

pub async fn remove_reseller_admin(ctx: &Ctx, panel: &mut Panel, admin_id: i64) -> PanelResult<()> {
    with_auth_retry(ctx, panel, |client| async move {
        client.pasarguard()?.remove_admin_by_id(admin_id).await
    })
    .await
}

/// The panel itself says the admin does not exist; a wrong URL answers 404 with another detail.
fn is_admin_missing(err: &PanelError) -> bool {
    err.is_not_found()
        && err
            .body()
            .and_then(|body| serde_json::from_str::<serde_json::Value>(body).ok())
            .is_some_and(|body| body["detail"] == "Admin not found")
}

pub async fn purge_reseller_admin(ctx: &Ctx, panel: &mut Panel, account: &ResellerAccount) -> (i64, bool) {
    let Some(admin_id) = account.panel_admin_id.filter(|id| *id != 0) else {
        tracing::error!("purge skipped: account={} has no panel_admin_id", account.code);
        return (0, false);
    };
    let deleted_users = match delete_reseller_admin_users(ctx, panel, admin_id).await {
        Ok(count) => count,
        Err(err) if is_admin_missing(&err) => 0,
        Err(err) => {
            tracing::error!("delete reseller admin users failed admin_id={admin_id}, admin kept: {err}");
            return (0, false);
        }
    };
    if let Err(err) = remove_reseller_admin(ctx, panel, admin_id).await
        && !is_admin_missing(&err)
    {
        tracing::error!("remove reseller admin failed admin_id={admin_id}: {err}");
        return (deleted_users, false);
    }
    (deleted_users, true)
}
