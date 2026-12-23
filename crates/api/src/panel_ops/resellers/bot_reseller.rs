use pgb_core::i18n::fa;
use pgb_services::LogText;
use std::sync::LazyLock;

use pgb_domain::db::SqlValue;
use pgb_domain::models::consts::bot_reseller::{
    DISABLED_BY_ADMIN, GRANT_APPROVED, GRANT_PENDING, GRANT_REJECTED, GRANT_REVOKED, NAMING_TELEGRAM_ID,
    RESELLER_ACTIVE, RESELLER_SUSPENDED,
};
use pgb_domain::models::{BotReseller, BotResellerGrant, BotResellerUser};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::bot_reseller as repo;
use pgb_services::Ctx;
use pgb_services::bot_reseller::core::grant_terms;
use pgb_services::bot_reseller::notify::{log_event, notify_reseller};
use pgb_services::bot_reseller::panel::{bulk_set_enabled, keep_live_users};
use pgb_services::bot_reseller::users::{ResellerError, delete_reseller_user};
use pgb_services::panels::auth::with_auth_retry;
use pgb_services::panels::{Panel, load_panel};
use regex::Regex;

static AFFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9]{1,12}$").expect("valid affix pattern"));

#[derive(Debug)]
pub enum Refusal {
    Refused(String),
    Internal(anyhow::Error),
}

pub type Refusable<T> = Result<T, Refusal>;

fn refused<T>(message: &str) -> Refusable<T> {
    Err(Refusal::Refused(message.to_string()))
}

impl From<anyhow::Error> for Refusal {
    fn from(err: anyhow::Error) -> Self {
        Self::Internal(err)
    }
}

impl From<sqlx::Error> for Refusal {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(err.into())
    }
}

impl From<pgb_panel::PanelError> for Refusal {
    fn from(err: pgb_panel::PanelError) -> Self {
        Self::Internal(err.into())
    }
}

fn from_service(err: ResellerError) -> Refusal {
    match err {
        ResellerError::Refused(message) => Refusal::Refused(message),
        ResellerError::Internal(err) => Refusal::Internal(err),
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Terms {
    pub price_per_gb: Option<i64>,
    pub max_users: Option<i64>,
    pub max_user_gb: Option<f64>,
    pub max_user_days: Option<i64>,
}

impl Terms {
    pub fn columns(&self) -> Vec<(&'static str, SqlValue)> {
        vec![
            ("price_per_gb", self.price_per_gb.into()),
            ("max_users", self.max_users.into()),
            ("max_user_gb", self.max_user_gb.into()),
            ("max_user_days", self.max_user_days.into()),
        ]
    }
}

fn clean_affix(raw: &str) -> Refusable<String> {
    let value = raw.trim().to_lowercase();
    if value.is_empty() || value == NAMING_TELEGRAM_ID {
        return Ok(value);
    }
    if !AFFIX_RE.is_match(&value) {
        return refused(fa("api_bot_resellers.affix_rule"));
    }
    Ok(value)
}

pub async fn set_naming(ctx: &Ctx, reseller_id: i64, prefix: &str, suffix: &str) -> Refusable<()> {
    let db = &ctx.app.db;
    let Some(reseller) = repo::get_reseller(db, reseller_id).await? else {
        return refused(fa("api_bot_resellers.reseller_not_found"));
    };
    let prefix = clean_affix(prefix)?;
    let suffix = clean_affix(suffix)?;
    let values = vec![
        ("username_prefix", prefix.into()),
        ("username_suffix", suffix.into()),
    ];
    if !repo::update_reseller(db, reseller.id, values).await {
        return refused(fa("api_bot_resellers.settings_not_saved"));
    }
    Ok(())
}

pub async fn approve_grant(
    ctx: &Ctx,
    grant_id: i64,
    actor_id: i64,
    terms: Terms,
) -> Refusable<BotResellerGrant> {
    let db = &ctx.app.db;
    let Some(grant) = repo::get_grant(db, grant_id).await? else {
        return refused(fa("api_bot_resellers.request_not_found"));
    };
    if grant.status == GRANT_APPROVED {
        return refused(fa("api_bot_resellers.request_already_approved"));
    }
    let service = repo::get_service(db, grant.service_id).await?;
    let reseller = repo::get_reseller(db, grant.reseller_id).await?;
    let (Some(service), Some(reseller)) = (service, reseller) else {
        return refused(fa("api_bot_resellers.service_or_reseller_not_found"));
    };
    let mut values = vec![("reject_reason", SqlValue::null_text())];
    values.extend(terms.columns());
    let Some(grant) = repo::decide_grant(db, grant.id, GRANT_APPROVED, Some(actor_id), values).await? else {
        return refused(fa("api_bot_resellers.approval_not_saved"));
    };
    let price = fmt_int_commas(grant_terms(&grant, &service).price_per_gb);
    notify_reseller(
        ctx,
        reseller.telegram_id,
        "bot_reseller_approved",
        true,
        &[("service", service.name.clone()), ("price", price.clone())],
    )
    .await;
    let log = LogText::t(
        "admin_logs.bot_reseller_approved",
        &[
            ("user_id", &reseller.telegram_id),
            ("price", &price),
            ("admin_id", &actor_id),
            ("service", &service.name),
        ],
    );
    log_event(ctx, log).await;
    Ok(grant)
}

pub async fn reject_grant(ctx: &Ctx, grant_id: i64, actor_id: i64, reason: Option<&str>) -> Refusable<()> {
    let db = &ctx.app.db;
    let grant = repo::get_grant(db, grant_id).await?;
    let Some(grant) = grant.filter(|grant| grant.status == GRANT_PENDING) else {
        return refused(fa("api_bot_resellers.no_pending_request"));
    };
    let service = repo::get_service(db, grant.service_id).await?;
    let reseller = repo::get_reseller(db, grant.reseller_id).await?;
    let reason: String = reason.unwrap_or("").trim().chars().take(300).collect();
    let reason = (!reason.is_empty()).then_some(reason);
    let values = vec![("reject_reason", reason.clone().into())];
    if repo::decide_grant(db, grant.id, GRANT_REJECTED, Some(actor_id), values)
        .await?
        .is_none()
    {
        return refused(fa("api_bot_resellers.rejection_not_saved"));
    }
    if let Some(reseller) = reseller {
        let service_name = service.map_or_else(|| "-".to_string(), |service| service.name);
        notify_reseller(
            ctx,
            reseller.telegram_id,
            "bot_reseller_rejected",
            false,
            &[
                ("service", service_name),
                ("reason", reason.unwrap_or_else(|| "-".into())),
            ],
        )
        .await;
    }
    Ok(())
}

pub async fn grant_manually(
    ctx: &Ctx,
    telegram_id: i64,
    service_id: i64,
    actor_id: i64,
    terms: Terms,
) -> Refusable<()> {
    let db = &ctx.app.db;
    let Some(service) = repo::get_service(db, service_id).await? else {
        return refused(fa("api_bot_resellers.service_not_found"));
    };
    let Some(reseller) = repo::ensure_reseller(db, telegram_id).await? else {
        return refused(fa("api_bot_resellers.reseller_not_created"));
    };
    let (grant, reason) = repo::request_grant(db, reseller.id, service.id).await;
    if reason.as_deref() == Some(GRANT_APPROVED) {
        return refused(fa("api_bot_resellers.service_already_granted"));
    }
    let Some(grant) = grant else {
        return refused(fa("api_bot_resellers.grant_not_saved"));
    };
    approve_grant(ctx, grant.id, actor_id, terms).await?;
    Ok(())
}

pub async fn revoke_grant(ctx: &Ctx, grant_id: i64, actor_id: i64) -> Refusable<i64> {
    let db = &ctx.app.db;
    let grant = repo::get_grant(db, grant_id).await?;
    let Some(grant) = grant.filter(|grant| grant.status == GRANT_APPROVED) else {
        return refused(fa("api_bot_resellers.no_active_service"));
    };
    let Some(reseller) = repo::get_reseller(db, grant.reseller_id).await? else {
        return refused(fa("api_bot_resellers.reseller_not_found"));
    };
    let users = repo::list_users(db, reseller.id, Some(grant.service_id)).await?;
    let mut removed = 0;
    for user in &users {
        delete_user_by_admin(ctx, &reseller, user).await?;
        removed += 1;
    }
    repo::decide_grant(db, grant.id, GRANT_REVOKED, Some(actor_id), Vec::new()).await?;
    let service = repo::get_service(db, grant.service_id).await?;
    notify_reseller(
        ctx,
        reseller.telegram_id,
        "bot_reseller_revoked",
        false,
        &[(
            "service",
            service.map_or_else(|| "-".to_string(), |service| service.name),
        )],
    )
    .await;
    Ok(removed)
}

pub async fn delete_user_by_admin(
    ctx: &Ctx,
    reseller: &BotReseller,
    user: &BotResellerUser,
) -> Refusable<()> {
    delete_reseller_user(ctx, reseller, user)
        .await
        .map_err(from_service)
}

async fn switch_users(ctx: &Ctx, reseller: &BotReseller, enabled: bool) -> Refusable<i64> {
    let db = &ctx.app.db;
    let wanted = enabled.then_some(DISABLED_BY_ADMIN);
    let users = repo::list_users(db, reseller.id, None).await?;
    let mut by_panel: Vec<(i64, Vec<BotResellerUser>)> = Vec::new();
    for user in users
        .into_iter()
        .filter(|user| user.disabled_by.as_deref() == wanted)
    {
        match by_panel.iter_mut().find(|(code, _)| *code == user.panel_code) {
            Some((_, group)) => group.push(user),
            None => by_panel.push((user.panel_code, vec![user])),
        }
    }
    let mut switched = 0;
    for (panel_code, panel_users) in by_panel {
        let Some(mut panel) = load_panel(ctx, panel_code).await? else {
            continue;
        };
        let panel_users = keep_live_users(ctx, &mut panel, panel_users).await?;
        let ids: Vec<i64> = panel_users.iter().map(|user| user.panel_user_id).collect();
        bulk_set_enabled(ctx, &mut panel, &ids, enabled).await?;
        let rows: Vec<i64> = panel_users.iter().map(|user| user.id).collect();
        repo::set_disabled_by(db, &rows, (!enabled).then_some(DISABLED_BY_ADMIN)).await?;
        switched += panel_users.len() as i64;
    }
    Ok(switched)
}

pub async fn suspend(ctx: &Ctx, reseller_id: i64) -> Refusable<i64> {
    let db = &ctx.app.db;
    let Some(reseller) = repo::get_reseller(db, reseller_id).await? else {
        return refused(fa("api_bot_resellers.reseller_not_found"));
    };
    if reseller.status == RESELLER_SUSPENDED {
        return refused(fa("api_bot_resellers.already_suspended"));
    }
    let count = switch_users(ctx, &reseller, false).await?;
    repo::update_reseller(db, reseller.id, vec![("status", RESELLER_SUSPENDED.into())]).await;
    notify_reseller(
        ctx,
        reseller.telegram_id,
        "bot_reseller_suspended",
        false,
        &[("count", count.to_string())],
    )
    .await;
    Ok(count)
}

pub async fn unsuspend(ctx: &Ctx, reseller_id: i64) -> Refusable<i64> {
    let db = &ctx.app.db;
    let reseller = repo::get_reseller(db, reseller_id).await?;
    let Some(reseller) = reseller.filter(|reseller| reseller.status == RESELLER_SUSPENDED) else {
        return refused(fa("api_bot_resellers.not_suspended"));
    };
    let count = switch_users(ctx, &reseller, true).await?;
    repo::update_reseller(db, reseller.id, vec![("status", RESELLER_ACTIVE.into())]).await;
    Ok(count)
}

pub struct PanelGroup {
    pub id: i64,
    pub name: String,
}

pub async fn panel_groups(ctx: &Ctx, panel: &mut Panel) -> anyhow::Result<Vec<PanelGroup>> {
    let groups = with_auth_retry(ctx, panel, |client| async move {
        pgb_panel::auth::list_groups(&client).await
    })
    .await?;
    Ok(groups
        .into_iter()
        .map(|(id, name)| PanelGroup { id, name })
        .collect())
}
