use std::time::Instant;

use pgb_core::i18n::fa;
use pgb_core::time::now_secs;
use pgb_domain::db::json_truthy;
use pgb_domain::format::conversions::{day_to_timestamp, gigabytes_to_bytes};
use pgb_domain::models::{Panels, Settings, User};
use pgb_domain::repo::services::{self, ServiceLookup};
use pgb_domain::repo::user::{claim_trial, read_user, release_trial};
use pgb_domain::repo::{panels, settings, trial_records};
use pgb_panel::models::{DataLimitResetStrategy, UserCreate, UserResponse};
use pgb_panel::{PanelError, PanelResult};
use rand::Rng;
use serde_json::Value;

use super::auth::{Panel, with_auth_retry};
use super::groups::panel_group_ids;
use crate::Ctx;
use crate::bot_reseller::users::{expire_timestamp, subscription_url};
use crate::channel_gate::get_not_joined_channels;
use crate::webapp::panel_settings::{panel_test_duration_days, panel_test_volume_gb};

const EXPIRE_SLACK: i64 = 300;

fn already_claimed() -> &'static str {
    fa("free_trial.already_claimed")
}

fn unavailable() -> &'static str {
    fa("free_trial.unavailable")
}

pub fn is_iranian_number(number: Option<&str>) -> bool {
    number.is_some_and(|n| n.starts_with("+98") || n.starts_with("98"))
}

pub fn phone_required(setting: Option<&Settings>, user: Option<&User>) -> bool {
    setting.is_none_or(|s| s.flag("test_phone_verify"))
        && !is_iranian_number(user.and_then(|u| u.number.as_deref()))
}

pub fn admin_unlimited_trial(ctx: &Ctx, user_id: i64, setting: Option<&Settings>) -> bool {
    setting.is_some_and(|setting| setting.flag("admin_unlimited_trial"))
        && ctx.app.config.admin_ids.contains(&user_id)
}

fn panel_test_enabled(panel: &Panels) -> bool {
    if !panel.enable.unwrap_or(false) {
        return false;
    }
    match &panel.test_settings {
        Value::Object(map) => map.get("enabled").is_some_and(json_truthy),
        _ => false,
    }
}

pub async fn trial_panels(ctx: &Ctx, setting: Option<&Settings>) -> anyhow::Result<Vec<Panels>> {
    let all = panels::get_all_panels(&ctx.app.db).await?;
    let chosen: Vec<Panels> = all.iter().filter(|p| panel_test_enabled(p)).cloned().collect();
    if !chosen.is_empty() {
        return Ok(chosen);
    }
    let legacy = setting.and_then(|s| s.get_i64("test_panel_id")).unwrap_or(0);
    if legacy == 0 {
        return Ok(Vec::new());
    }
    Ok(all
        .into_iter()
        .filter(|panel| panel.code == legacy && panel.enable.unwrap_or(false))
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrialReason {
    Eligible,
    Unavailable,
    Claimed,
    Membership,
    Phone,
}

impl TrialReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::Unavailable => "unavailable",
            Self::Claimed => "claimed",
            Self::Membership => "membership",
            Self::Phone => "phone",
        }
    }

    fn refusal(self) -> Option<&'static str> {
        match self {
            Self::Eligible => None,
            Self::Unavailable => Some(unavailable()),
            Self::Claimed => Some(already_claimed()),
            Self::Membership => Some(fa("free_trial.membership_required")),
            Self::Phone => Some(fa("free_trial.phone_required")),
        }
    }
}

pub struct TrialOptions {
    pub reason: TrialReason,
    pub panels: Vec<Panels>,
    pub unlimited: bool,
}

pub async fn options(ctx: &Ctx, user_id: i64) -> anyhow::Result<TrialOptions> {
    let setting = settings::get_settings(&ctx.app.db).await;
    let unlimited = admin_unlimited_trial(ctx, user_id, setting.as_deref());
    let closed = |reason| TrialOptions {
        reason,
        panels: Vec::new(),
        unlimited,
    };
    let user = read_user(&ctx.app.db, user_id).await?;
    let (Some(setting), Some(user)) = (setting.as_deref(), user) else {
        return Ok(closed(TrialReason::Unavailable));
    };
    if !setting.flag("bot_mode") && !ctx.app.config.admin_ids.contains(&user_id) {
        return Ok(closed(TrialReason::Unavailable));
    }
    if !unlimited && !setting.flag("test_mode") {
        return Ok(closed(TrialReason::Unavailable));
    }
    if !unlimited && user.tested.unwrap_or(false) {
        return Ok(closed(TrialReason::Claimed));
    }
    let panels = trial_panels(ctx, Some(setting)).await?;
    if panels.is_empty() {
        return Ok(closed(TrialReason::Unavailable));
    }
    if !unlimited && !get_not_joined_channels(ctx, user_id, false).await?.is_empty() {
        return Ok(closed(TrialReason::Membership));
    }
    if !unlimited && phone_required(Some(setting), Some(&user)) {
        return Ok(closed(TrialReason::Phone));
    }
    Ok(TrialOptions {
        reason: TrialReason::Eligible,
        panels,
        unlimited,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum TrialError {
    #[error("{0}")]
    Refused(&'static str),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

pub struct TrialAccount {
    pub code: i64,
    pub username: String,
    pub panel: Panels,
    pub user: UserResponse,
    pub subscription_url: String,
    pub volume_gb: f64,
    pub duration_days: i64,
    pub creation_time: f64,
}

enum ProvisionError {
    Trial(TrialError),
    // The commit itself failed, so the service may still have been saved: undo nothing.
    SaveUncertain(sqlx::Error),
}

impl<E: Into<anyhow::Error>> From<E> for ProvisionError {
    fn from(err: E) -> Self {
        Self::Trial(TrialError::Failed(err.into()))
    }
}

pub async fn claim(ctx: &Ctx, user_id: i64, panel_code: i64) -> Result<TrialAccount, TrialError> {
    let eligibility = options(ctx, user_id).await?;
    if let Some(message) = eligibility.reason.refusal() {
        return Err(TrialError::Refused(message));
    }
    let panel = eligibility
        .panels
        .into_iter()
        .find(|panel| panel.code == panel_code)
        .ok_or(TrialError::Refused(unavailable()))?;

    let db = &ctx.app.db;
    let started = Instant::now();
    // Taken before the panel call, so two parallel requests get one trial.
    if !eligibility.unlimited && !claim_trial(db, user_id).await.map_err(anyhow::Error::from)? {
        return Err(TrialError::Refused(already_claimed()));
    }
    match provision(ctx, user_id, panel, started).await {
        Ok(account) => Ok(account),
        Err(ProvisionError::SaveUncertain(err)) => {
            tracing::error!("saving the trial service of {user_id} may have failed: {err}");
            Err(TrialError::Failed(err.into()))
        }
        Err(ProvisionError::Trial(error)) => {
            if !eligibility.unlimited
                && let Err(err) = release_trial(db, user_id).await
            {
                tracing::error!("could not release the trial reservation of {user_id}: {err}");
            }
            Err(error)
        }
    }
}

async fn unused_code(ctx: &Ctx) -> Result<i64, ProvisionError> {
    for _ in 0..20 {
        let code: i64 = rand::rng().random_range(10_000..=9_999_999);
        if !matches!(
            services::get_service(&ctx.app.db, code).await,
            ServiceLookup::Found(_)
        ) {
            return Ok(code);
        }
    }
    Err(ProvisionError::Trial(TrialError::Refused(unavailable())))
}

fn is_conflict(err: &PanelError) -> bool {
    err.status() == Some(409)
}

// A leftover user with the same name must not pass for the one this request created.
fn is_this_claims_user(found: &UserResponse, payload: &UserCreate, expires_at: i64) -> bool {
    found.note == payload.note
        && found.used_traffic == 0
        && found.data_limit.unwrap_or(0) == payload.data_limit.unwrap_or(0)
        && expire_timestamp(found).is_some_and(|expire| (expire - expires_at).abs() <= EXPIRE_SLACK)
}

async fn create_on_panel(
    ctx: &Ctx,
    panel: &mut Panel,
    user_id: i64,
    payload: &UserCreate,
    expires_at: i64,
) -> PanelResult<UserResponse> {
    let created = with_auth_retry(ctx, panel, |client| {
        let payload = payload.clone();
        async move { client.add_user_for(user_id, &payload).await }
    })
    .await;
    let error = match created {
        Ok(user) => return Ok(user),
        Err(err) if is_conflict(&err) => return Err(err),
        Err(err) => err,
    };
    tracing::warn!(
        "trial create on panel {} failed ({error}); checking whether it went through",
        panel.code()
    );
    let found = with_auth_retry(ctx, panel, |client| {
        let username = payload.username.clone();
        async move { client.get_user_by_username(&username).await }
    })
    .await;
    match found {
        Ok(found) if is_this_claims_user(&found, payload, expires_at) => Ok(found),
        Ok(_) => Err(error),
        Err(err) => {
            if !err.is_not_found() {
                tracing::error!("trial lookup on panel {} failed: {err}", panel.code());
            }
            Err(error)
        }
    }
}

async fn provision(
    ctx: &Ctx,
    user_id: i64,
    panel: Panels,
    started: Instant,
) -> Result<TrialAccount, ProvisionError> {
    let volume_gb = panel_test_volume_gb(&panel);
    let duration_days = panel_test_duration_days(&panel);
    let data_limit = gigabytes_to_bytes(volume_gb);
    let mut code = unused_code(ctx).await?;
    let group_ids = panel_group_ids(ctx, &panel).await?;
    let mut handle = Panel::new(panel.clone());

    let mut retried = false;
    let (user, username, expires_at) = loop {
        let expires_at = day_to_timestamp(duration_days);
        let mut payload = UserCreate::new(format!("test_{code}"));
        payload.group_ids = Some(group_ids.clone());
        payload.data_limit = Some(data_limit);
        payload.expire = Some(expires_at.into());
        payload.note = Some(format!("{user_id}\ntest"));
        payload.data_limit_reset_strategy = Some(DataLimitResetStrategy::NoReset);
        match create_on_panel(ctx, &mut handle, user_id, &payload, expires_at).await {
            Ok(user) => break (user, payload.username, expires_at),
            Err(err) if is_conflict(&err) && !retried => {
                retried = true;
                code = unused_code(ctx).await?;
            }
            Err(err) => return Err(err.into()),
        }
    };

    let account = TrialAccount {
        code,
        username,
        subscription_url: subscription_url(&handle, &user),
        panel,
        user,
        volume_gb,
        duration_days,
        creation_time: 0.0,
    };
    match save(ctx, user_id, &account, data_limit, expires_at).await {
        Ok(()) => Ok(TrialAccount {
            creation_time: started.elapsed().as_secs_f64(),
            ..account
        }),
        Err(ProvisionError::Trial(error)) => {
            let panel_user_id = account.user.id;
            let removed = with_auth_retry(ctx, &mut handle, |client| async move {
                client.remove_user_by_id(panel_user_id).await
            })
            .await;
            if let Err(err) = removed
                && !err.is_not_found()
            {
                tracing::error!(
                    "could not remove trial panel user {} on panel {}: {err}",
                    account.username,
                    account.panel.code
                );
            }
            Err(ProvisionError::Trial(error))
        }
        Err(uncertain) => Err(uncertain),
    }
}

async fn save(
    ctx: &Ctx,
    user_id: i64,
    account: &TrialAccount,
    data_limit: i64,
    expires_at: i64,
) -> Result<(), ProvisionError> {
    if account.subscription_url.is_empty() {
        return Err(ProvisionError::Trial(TrialError::Refused(unavailable())));
    }
    let package_size = account
        .user
        .data_limit
        .filter(|limit| *limit != 0)
        .unwrap_or(data_limit);
    let expiration = expire_timestamp(&account.user).unwrap_or(expires_at);
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    services::insert_service(
        db,
        &mut tx,
        vec![
            ("code", account.code.into()),
            ("username", account.username.clone().into()),
            ("enable", true.into()),
            ("in_panel", account.panel.code.into()),
            ("panel_userid", account.user.id.into()),
            ("id", user_id.into()),
            ("package_size", package_size.into()),
            ("createtime", now_secs().into()),
            ("period_start", now_secs().into()),
            ("expiration_time", expiration.into()),
            ("is_test", true.into()),
        ],
    )
    .await?;
    trial_records::insert(
        db,
        &mut tx,
        vec![
            ("service_code", account.code.into()),
            ("user_id", user_id.into()),
            ("panel_code", account.panel.code.into()),
            ("data_limit", package_size.into()),
            ("started_at", now_secs().into()),
        ],
    )
    .await?;
    tx.commit().await.map_err(ProvisionError::SaveUncertain)
}
