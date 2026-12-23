use std::collections::HashMap;
use std::sync::LazyLock;

use pgb_core::i18n::{fa, fa_with};
use pgb_core::time::now_secs;
use pgb_domain::format::conversions::{day_to_timestamp, gigabytes_to_bytes};
use pgb_domain::models::consts::bot_reseller::{
    DISABLED_BY_ADMIN, DISABLED_BY_RESELLER, GRANT_APPROVED, NAMING_TELEGRAM_ID, RESELLER_FROZEN,
    RESELLER_SUSPENDED,
};
use pgb_domain::models::{BotReseller, BotResellerGrant, BotResellerService, BotResellerUser};
use pgb_domain::pyfmt::{fmt_g, fmt_int_commas, py_round};
use pgb_domain::repo::bot_reseller::{self as repo, GB, UsageReading, load_group_ids};
use pgb_panel::PanelError;
use pgb_panel::models::{DataLimitResetStrategy, UserCreate, UserModify, UserResponse, UserStatus};
use regex::Regex;

use super::core::{GrantTerms, grant_terms, min_start_balance, prices_for, start_short};
use super::panel::{is_same_user, traffic_counter};
use crate::Ctx;
use crate::panels::auth::with_auth_retry;
use crate::panels::{Panel, load_panel};

static NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9_]{1,20}[a-z0-9]$").expect("valid name pattern"));

pub const USERNAME_MAX: usize = 32;

#[derive(Debug)]
pub enum ResellerError {
    Refused(String),
    Internal(anyhow::Error),
}

impl ResellerError {
    pub fn refused(message: impl Into<String>) -> Self {
        Self::Refused(message.into())
    }
}

impl From<anyhow::Error> for ResellerError {
    fn from(err: anyhow::Error) -> Self {
        Self::Internal(err)
    }
}

impl From<sqlx::Error> for ResellerError {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(err.into())
    }
}

impl From<PanelError> for ResellerError {
    fn from(err: PanelError) -> Self {
        Self::Internal(err.into())
    }
}

pub type ResellerResult<T> = Result<T, ResellerError>;

pub struct ResellerContext {
    pub reseller: BotReseller,
    pub grants: Vec<BotResellerGrant>,
    pub services: HashMap<i64, BotResellerService>,
}

impl ResellerContext {
    pub fn approved(&self) -> Vec<&BotResellerGrant> {
        self.grants
            .iter()
            .filter(|grant| grant.status == GRANT_APPROVED && self.services.contains_key(&grant.service_id))
            .collect()
    }

    pub fn terms(&self, service_id: i64) -> Option<GrantTerms> {
        self.approved()
            .into_iter()
            .find(|grant| grant.service_id == service_id)
            .map(|grant| grant_terms(grant, &self.services[&grant.service_id]))
    }
}

pub fn affix_value(raw: &str, telegram_id: i64) -> String {
    if raw == NAMING_TELEGRAM_ID {
        telegram_id.to_string()
    } else {
        raw.to_string()
    }
}

pub fn build_username(reseller: &BotReseller, name: &str) -> String {
    [
        affix_value(&reseller.username_prefix, reseller.telegram_id),
        name.to_string(),
        affix_value(&reseller.username_suffix, reseller.telegram_id),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("_")
}

pub fn user_cost(user: &BotResellerUser, price_per_gb: f64) -> i64 {
    py_round(user.baseline_bytes as f64 / GB as f64 * price_per_gb)
}

pub fn subscription_url(panel: &Panel, user: &UserResponse) -> String {
    let url = user.subscription_url.clone().unwrap_or_default();
    if !url.is_empty() && !url.starts_with("http") {
        return format!("{}{url}", panel.base_url());
    }
    url
}

pub fn expire_timestamp(user: &UserResponse) -> Option<i64> {
    user.expire
        .as_ref()
        .map(|expire| expire.timestamp())
        .filter(|ts| *ts != 0)
}

fn note_value(note: Option<&str>) -> Option<String> {
    let note: String = note.unwrap_or("").trim().chars().take(200).collect();
    (!note.is_empty()).then_some(note)
}

pub async fn load_context(
    ctx: &Ctx,
    telegram_id: i64,
    require_active_grant: bool,
) -> ResellerResult<ResellerContext> {
    let db = &ctx.app.db;
    let Some(reseller) = repo::get_reseller_by_user(db, telegram_id).await? else {
        return Err(ResellerError::refused(fa("bot_reseller_users.not_reseller")));
    };
    let grants = repo::list_grants(db, Some(reseller.id), None, None).await?;
    let service_ids: Vec<i64> = grants.iter().map(|grant| grant.service_id).collect();
    let services = repo::get_services(db, &service_ids).await?;
    let context = ResellerContext {
        reseller,
        grants,
        services,
    };
    if require_active_grant && context.approved().is_empty() {
        return Err(ResellerError::refused(fa("bot_reseller_users.not_reseller")));
    }
    Ok(context)
}

async fn panel_for(ctx: &Ctx, code: i64) -> ResellerResult<Panel> {
    load_panel(ctx, code)
        .await?
        .filter(|panel| panel.row.kind().supports_resellers())
        .ok_or_else(|| ResellerError::refused(fa("bot_reseller_users.panel_unavailable")))
}

async fn owned_user(
    ctx: &Ctx,
    context: &ResellerContext,
    user_row_id: i64,
) -> ResellerResult<BotResellerUser> {
    match repo::get_user(&ctx.app.db, user_row_id).await? {
        Some(user) if user.reseller_id == context.reseller.id && user.deleted_at.is_none() => Ok(user),
        _ => Err(ResellerError::refused(fa("manage_user.user_not_found"))),
    }
}

fn check_can_change(context: &ResellerContext) -> ResellerResult<()> {
    if context.reseller.status == RESELLER_SUSPENDED {
        return Err(ResellerError::refused(fa("bot_reseller_users.suspended")));
    }
    if context.reseller.status == RESELLER_FROZEN {
        return Err(ResellerError::refused(fa("bot_reseller_users.wallet_empty")));
    }
    Ok(())
}

fn check_limits(terms: &GrantTerms, gb: f64, days: i64) -> ResellerResult<()> {
    if gb < 0.0 || days < 0 {
        return Err(ResellerError::refused(fa("bot_reseller_users.negative_limits")));
    }
    if terms.max_user_gb != 0.0 {
        if gb == 0.0 {
            return Err(ResellerError::refused(fa(
                "bot_reseller_users.unlimited_volume_refused",
            )));
        }
        if gb > terms.max_user_gb {
            return Err(ResellerError::Refused(fa_with(
                "bot_reseller_users.max_volume",
                &[("volume", &fmt_g(terms.max_user_gb))],
            )));
        }
    }
    if terms.max_user_days != 0 {
        if days == 0 {
            return Err(ResellerError::refused(fa(
                "bot_reseller_users.unlimited_time_refused",
            )));
        }
        if days > terms.max_user_days {
            return Err(ResellerError::Refused(fa_with(
                "bot_reseller_users.max_days",
                &[("days", &terms.max_user_days)],
            )));
        }
    }
    Ok(())
}

pub async fn get_panel_user(
    ctx: &Ctx,
    panel: &mut Panel,
    user: &BotResellerUser,
) -> ResellerResult<Option<UserResponse>> {
    let panel_user_id = user.panel_user_id;
    let result = with_auth_retry(ctx, panel, |client| async move {
        client.get_user_by_id(panel_user_id).await
    })
    .await;
    match result {
        Ok(panel_user) => Ok(Some(panel_user).filter(|found| is_same_user(user, found))),
        Err(PanelError::Status(status)) if status.status == 404 => Ok(None),
        Err(err) => Err(err.into()),
    }
}

async fn require_panel_user(
    ctx: &Ctx,
    panel: &mut Panel,
    user: &BotResellerUser,
) -> ResellerResult<UserResponse> {
    get_panel_user(ctx, panel, user)
        .await?
        .ok_or_else(|| ResellerError::refused(fa("manage_user.user_not_found")))
}

async fn modify_panel_user(
    ctx: &Ctx,
    panel: &mut Panel,
    panel_user_id: i64,
    payload: UserModify,
) -> ResellerResult<UserResponse> {
    let payload = &payload;
    Ok(with_auth_retry(ctx, panel, |client| async move {
        client.modify_user_by_id(panel_user_id, payload).await
    })
    .await?)
}

async fn remove_panel_user(ctx: &Ctx, panel: &mut Panel, panel_user_id: i64) -> ResellerResult<()> {
    let result = with_auth_retry(ctx, panel, |client| async move {
        client.remove_user_by_id(panel_user_id).await
    })
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(PanelError::Status(status)) if status.status == 404 => Ok(()),
        Err(err) => Err(err.into()),
    }
}

async fn settle_user(
    ctx: &Ctx,
    reseller: &BotReseller,
    user: &BotResellerUser,
    panel_user: &UserResponse,
) -> ResellerResult<()> {
    let reading = UsageReading {
        counter: traffic_counter(panel_user),
        baseline: user.baseline_bytes,
    };
    let readings = HashMap::from([(user.id, reading)]);
    let prices = prices_for(ctx, reseller.id).await?;
    let result = repo::apply_usage(&ctx.app.db, reseller.id, &readings, &prices, None).await;
    if !result.ok || result.skipped > 0 {
        return Err(ResellerError::refused(fa("bot_reseller_users.usage_not_saved")));
    }
    Ok(())
}

async fn wallet_balance(ctx: &Ctx, telegram_id: i64) -> ResellerResult<i64> {
    Ok(repo::balances(&ctx.app.db, &[telegram_id])
        .await?
        .get(&telegram_id)
        .copied()
        .unwrap_or(0))
}

async fn require_funds(ctx: &Ctx, context: &ResellerContext) -> ResellerResult<()> {
    if wallet_balance(ctx, context.reseller.telegram_id).await? <= 0 {
        return Err(ResellerError::refused(fa("bot_reseller_users.wallet_low")));
    }
    Ok(())
}

pub async fn create_user(
    ctx: &Ctx,
    context: &ResellerContext,
    service_id: i64,
    name: &str,
    gb: f64,
    days: i64,
    note: Option<&str>,
) -> ResellerResult<(BotResellerUser, String)> {
    check_can_change(context)?;
    let terms = context
        .terms(service_id)
        .ok_or_else(|| ResellerError::refused(fa("bot_reseller_users.service_inactive")))?;
    let name = name.trim().to_lowercase();
    if !NAME_RE.is_match(&name) {
        return Err(ResellerError::refused(fa("bot_reseller_users.name_rule")));
    }
    check_limits(&terms, gb, days)?;

    let db = &ctx.app.db;
    let telegram_id = context.reseller.telegram_id;
    let balance = wallet_balance(ctx, telegram_id).await?;
    if balance <= 0 {
        return Err(ResellerError::refused(fa("bot_reseller_users.balance_needed")));
    }
    let counts = repo::count_users(db, context.reseller.id).await?;
    let minimum = min_start_balance(ctx).await;
    if start_short(balance, minimum, counts.values().sum()) > 0 {
        return Err(ResellerError::Refused(fa_with(
            "bot_reseller_users.min_balance",
            &[("amount", &fmt_int_commas(minimum))],
        )));
    }
    if terms.max_users != 0 && counts.get(&service_id).copied().unwrap_or(0) >= terms.max_users {
        return Err(ResellerError::Refused(fa_with(
            "bot_reseller_users.service_full",
            &[("count", &terms.max_users)],
        )));
    }

    let service = &context.services[&service_id];
    let mut panel = panel_for(ctx, service.panel_code).await?;
    let username = build_username(&context.reseller, &name);
    if username.chars().count() > USERNAME_MAX {
        return Err(ResellerError::Refused(fa_with(
            "bot_reseller_users.name_too_long",
            &[("username", &username), ("max", &USERNAME_MAX)],
        )));
    }
    let payload = UserCreate {
        group_ids: Some(load_group_ids(Some(&service.group_ids))),
        data_limit: Some(if gb != 0.0 { gigabytes_to_bytes(gb) } else { 0 }),
        expire: (days != 0).then(|| day_to_timestamp(days).into()),
        note: Some(format!("bot-reseller:{telegram_id}")),
        data_limit_reset_strategy: Some(DataLimitResetStrategy::NoReset),
        ..UserCreate::new(username.clone())
    };
    let payload = &payload;
    let created = match with_auth_retry(
        ctx,
        &mut panel,
        |client| async move { client.add_user(payload).await },
    )
    .await
    {
        Ok(created) => created,
        Err(PanelError::Status(status)) if matches!(status.status, 400 | 409 | 422) => {
            return Err(ResellerError::refused(fa("bot_reseller_users.name_taken")));
        }
        Err(err) => return Err(err.into()),
    };
    let row = repo::add_user(
        db,
        vec![
            ("reseller_id", context.reseller.id.into()),
            ("service_id", service.id.into()),
            ("panel_code", panel.code().into()),
            ("panel_user_id", created.id.into()),
            ("username", username.as_str().into()),
            ("display_name", name.as_str().into()),
            ("note", note_value(note).into()),
            ("baseline_bytes", traffic_counter(&created).into()),
        ],
    )
    .await;
    let Some(row) = row else {
        if let Err(cleanup) = remove_panel_user(ctx, &mut panel, created.id).await {
            tracing::error!(
                "bot reseller orphan cleanup failed panel_user={}: {cleanup:?}",
                created.id
            );
        }
        return Err(ResellerError::refused(fa("bot_reseller_users.user_not_saved")));
    };
    let url = subscription_url(&panel, &created);
    Ok((row, url))
}

pub async fn user_live(
    ctx: &Ctx,
    context: &ResellerContext,
    user_row_id: i64,
) -> ResellerResult<(BotResellerUser, Panel, Option<UserResponse>)> {
    let user = owned_user(ctx, context, user_row_id).await?;
    let mut panel = panel_for(ctx, user.panel_code).await?;
    let panel_user = get_panel_user(ctx, &mut panel, &user).await?;
    Ok((user, panel, panel_user))
}

pub async fn edit_user(
    ctx: &Ctx,
    context: &ResellerContext,
    user_row_id: i64,
    gb: f64,
    days: i64,
    note: Option<&str>,
) -> ResellerResult<()> {
    check_can_change(context)?;
    let user = owned_user(ctx, context, user_row_id).await?;
    let terms = context
        .terms(user.service_id)
        .ok_or_else(|| ResellerError::refused(fa("bot_reseller_users.service_inactive")))?;
    check_limits(&terms, gb, days)?;
    let mut panel = panel_for(ctx, user.panel_code).await?;
    let payload = UserModify {
        data_limit: Some(if gb != 0.0 { gigabytes_to_bytes(gb) } else { 0 }),
        expire: Some(if days != 0 { day_to_timestamp(days) } else { 0 }.into()),
        ..UserModify::default()
    };
    require_panel_user(ctx, &mut panel, &user).await?;
    modify_panel_user(ctx, &mut panel, user.panel_user_id, payload).await?;
    repo::update_user(&ctx.app.db, user.id, vec![("note", note_value(note).into())]).await;
    Ok(())
}

pub async fn extend_user(
    ctx: &Ctx,
    context: &ResellerContext,
    user_row_id: i64,
    gb: f64,
    days: i64,
) -> ResellerResult<()> {
    check_can_change(context)?;
    let user = owned_user(ctx, context, user_row_id).await?;
    let terms = context
        .terms(user.service_id)
        .ok_or_else(|| ResellerError::refused(fa("bot_reseller_users.service_inactive")))?;
    if gb < 0.0 || days < 0 {
        return Err(ResellerError::refused(fa("bot_reseller_users.negative_limits")));
    }
    let extra_bytes = gigabytes_to_bytes(gb);
    if extra_bytes <= 0 && days == 0 {
        return Err(ResellerError::refused(fa("bot_reseller_users.renewal_empty")));
    }
    require_funds(ctx, context).await?;
    let mut panel = panel_for(ctx, user.panel_code).await?;
    let current = require_panel_user(ctx, &mut panel, &user).await?;

    let mut payload = UserModify::default();
    if extra_bytes > 0 {
        let limit = current.data_limit.unwrap_or(0);
        if limit == 0 {
            return Err(ResellerError::refused(fa("bot_reseller_users.volume_unlimited")));
        }
        let total = limit + extra_bytes;
        if terms.max_user_gb != 0.0 && total > gigabytes_to_bytes(terms.max_user_gb) {
            return Err(ResellerError::Refused(fa_with(
                "bot_reseller_users.max_volume",
                &[("volume", &fmt_g(terms.max_user_gb))],
            )));
        }
        payload.data_limit = Some(total);
    }
    if days > 0 {
        let now = now_secs();
        let expire = expire_timestamp(&current)
            .ok_or_else(|| ResellerError::refused(fa("bot_reseller_users.time_unlimited")))?;
        let end = expire.max(now) + days * 86_400;
        if terms.max_user_days != 0 && end - now > terms.max_user_days * 86_400 {
            return Err(ResellerError::Refused(fa_with(
                "bot_reseller_users.max_days",
                &[("days", &terms.max_user_days)],
            )));
        }
        payload.expire = Some(end.into());
    }
    // The panel re-evaluates the status when a limit changes; a paused user stays paused.
    if user.disabled_by.is_some() || current.status == UserStatus::Disabled {
        payload.status = Some(UserStatus::Disabled);
    }
    modify_panel_user(ctx, &mut panel, user.panel_user_id, payload).await?;
    Ok(())
}

pub async fn set_user_enabled(
    ctx: &Ctx,
    context: &ResellerContext,
    user_row_id: i64,
    enabled: bool,
) -> ResellerResult<()> {
    let user = owned_user(ctx, context, user_row_id).await?;
    if enabled {
        check_can_change(context)?;
        if user.disabled_by.as_deref() == Some(DISABLED_BY_ADMIN) {
            return Err(ResellerError::refused(fa("bot_reseller_users.disabled_by_admin")));
        }
        require_funds(ctx, context).await?;
    }
    let mut panel = panel_for(ctx, user.panel_code).await?;
    let payload = UserModify {
        status: Some(if enabled {
            UserStatus::Active
        } else {
            UserStatus::Disabled
        }),
        ..UserModify::default()
    };
    let current = require_panel_user(ctx, &mut panel, &user).await?;
    let limit = current.data_limit.unwrap_or(0);
    let ended = expire_timestamp(&current).is_some_and(|expire| expire <= now_secs())
        || (limit > 0 && current.used_traffic >= limit);
    if enabled && ended {
        return Err(ResellerError::refused(fa("bot_reseller_users.renew_first")));
    }
    modify_panel_user(ctx, &mut panel, user.panel_user_id, payload).await?;
    let disabled_by = (!enabled).then_some(DISABLED_BY_RESELLER);
    repo::update_user(&ctx.app.db, user.id, vec![("disabled_by", disabled_by.into())]).await;
    Ok(())
}

pub async fn revoke_link(ctx: &Ctx, context: &ResellerContext, user_row_id: i64) -> ResellerResult<String> {
    check_can_change(context)?;
    let user = owned_user(ctx, context, user_row_id).await?;
    let mut panel = panel_for(ctx, user.panel_code).await?;
    require_panel_user(ctx, &mut panel, &user).await?;
    let panel_user_id = user.panel_user_id;
    let revoked = with_auth_retry(ctx, &mut panel, |client| async move {
        client.revoke_user_subscription_by_id(panel_user_id).await
    })
    .await?;
    Ok(subscription_url(&panel, &revoked))
}

pub async fn reset_user_usage(ctx: &Ctx, context: &ResellerContext, user_row_id: i64) -> ResellerResult<()> {
    check_can_change(context)?;
    let user = owned_user(ctx, context, user_row_id).await?;
    let mut panel = panel_for(ctx, user.panel_code).await?;
    let panel_user = require_panel_user(ctx, &mut panel, &user).await?;
    settle_user(ctx, &context.reseller, &user, &panel_user).await?;
    let panel_user_id = user.panel_user_id;
    with_auth_retry(ctx, &mut panel, |client| async move {
        client.reset_user_data_usage_by_id(panel_user_id).await
    })
    .await?;
    Ok(())
}

pub async fn delete_reseller_user(
    ctx: &Ctx,
    reseller: &BotReseller,
    user: &BotResellerUser,
) -> ResellerResult<()> {
    let mut panel = panel_for(ctx, user.panel_code).await?;
    if let Some(panel_user) = get_panel_user(ctx, &mut panel, user).await? {
        settle_user(ctx, reseller, user, &panel_user).await?;
        remove_panel_user(ctx, &mut panel, user.panel_user_id).await?;
    }
    repo::update_user(&ctx.app.db, user.id, vec![("deleted_at", now_secs().into())]).await;
    Ok(())
}

pub async fn delete_user(ctx: &Ctx, context: &ResellerContext, user_row_id: i64) -> ResellerResult<()> {
    if context.reseller.status == RESELLER_SUSPENDED {
        return Err(ResellerError::refused(fa("bot_reseller_users.suspended")));
    }
    let user = owned_user(ctx, context, user_row_id).await?;
    delete_reseller_user(ctx, &context.reseller, &user).await
}
