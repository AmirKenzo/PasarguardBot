use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures_util::future::join_all;
use pgb_core::i18n::tr;
use pgb_core::time::now_secs;
use pgb_domain::models::{Panels, Service, Settings};
use pgb_domain::repo::{panels as panels_repo, plans, services, settings as settings_repo};
use pgb_panel::client::GetUsersParams;
use pgb_panel::models::{UserResponse, UserStatus};
use pgb_panel::{DateTimeOrInt, PanelResult};

use crate::Ctx;
use crate::lifecycle::panel_api;
use crate::webapp::panel_settings::{panel_button_enabled, panel_has_volume_plans};

const EXPIRING_SOON_SECONDS: i64 = 3 * 86_400;
const LOW_VOLUME_RATIO: f64 = 0.10;
const FAIR_USAGE_PLAN_TYPES: [&str; 2] = ["fair_usage", "fair"];
const BYTES_PER_GB: f64 = (1024 * 1024 * 1024) as f64;
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(8);
const STATES_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Active,
    Expired,
    Limited,
    ExpiredLimited,
    Disabled,
    OnHold,
    Unknown,
}

impl ServiceState {
    fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Expired => "expired",
            Self::Limited => "limited",
            Self::ExpiredLimited => "expired_limited",
            Self::Disabled => "disabled",
            Self::OnHold => "on_hold",
            Self::Unknown => "unknown",
        }
    }

    fn is_usable(self) -> bool {
        matches!(self, Self::Active | Self::OnHold)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelReadError {
    PanelMissing,
    NotInPanel,
    UseridMissing,
    Unreachable,
}

// When `panel_available` is false the other fields hold only what the bot stored itself.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceSnapshot {
    pub code: i64,
    pub config_name: String,
    pub panel_name: String,
    pub panel_code: Option<i64>,
    pub owner_id: Option<i64>,
    pub is_test: bool,
    pub state: ServiceState,
    pub panel_available: bool,
    pub panel_error: Option<PanelReadError>,
    pub expire_at: Option<i64>,
    pub data_limit_bytes: Option<i64>,
    pub used_bytes: Option<i64>,
    pub remaining_bytes: Option<i64>,
    pub online_at: Option<i64>,
    pub expiring_soon: bool,
    pub low_volume: bool,
    pub can_renew: bool,
    pub can_buy_volume: bool,
}

impl ServiceSnapshot {
    pub fn unlimited(&self) -> bool {
        self.data_limit_bytes.is_some_and(|limit| limit <= 0)
    }
}

#[derive(Clone, Debug, Default)]
pub struct ServicesOverview {
    pub cards: Vec<ServiceSnapshot>,
}

impl ServicesOverview {
    pub fn total(&self) -> usize {
        self.cards.len()
    }

    pub fn count(&self, state: ServiceState) -> usize {
        self.cards.iter().filter(|card| card.state == state).count()
    }

    pub fn expiring_soon(&self) -> usize {
        self.cards
            .iter()
            .filter(|card| card.state == ServiceState::Active && card.expiring_soon)
            .count()
    }
}

fn text(name: &str) -> String {
    tr(&format!("support_snapshot.{name}"), &[])
}

pub fn state_label(state: ServiceState) -> String {
    text(&format!("state_{}", state.name()))
}

pub fn state_style(state: ServiceState) -> Option<&'static str> {
    match state {
        ServiceState::Active | ServiceState::OnHold => Some("success"),
        ServiceState::Expired | ServiceState::Limited | ServiceState::ExpiredLimited => Some("danger"),
        ServiceState::Disabled | ServiceState::Unknown => None,
    }
}

pub fn card_state_text(card: &ServiceSnapshot) -> String {
    if card.state == ServiceState::Active && card.expiring_soon {
        return text("short_expiring_soon");
    }
    text(&format!("short_{}", card.state.name()))
}

pub fn panel_error_text(error: Option<PanelReadError>) -> String {
    text(match error {
        Some(PanelReadError::PanelMissing) => "error_panel_missing",
        Some(PanelReadError::NotInPanel) => "error_not_in_panel",
        Some(PanelReadError::UseridMissing) => "error_panel_userid_missing",
        Some(PanelReadError::Unreachable) | None => "error_unreachable",
    })
}

pub fn service_warnings(snapshot: &ServiceSnapshot) -> Vec<String> {
    let mut warnings = Vec::new();
    if snapshot.expiring_soon {
        warnings.push(text("warning_expiring_soon"));
    }
    if snapshot.low_volume {
        warnings.push(text("warning_low_volume"));
    }
    warnings
}

pub fn service_belongs_to(service: &Service, user_id: i64) -> bool {
    service.id.unwrap_or(0) == user_id
}

fn is_expiring_soon(expire_at: Option<i64>, now: i64) -> bool {
    expire_at.is_some_and(|at| (1..=EXPIRING_SOON_SECONDS).contains(&(at - now)))
}

fn is_low_volume(data_limit: Option<i64>, remaining: Option<i64>) -> bool {
    match (data_limit, remaining) {
        (Some(limit), Some(remaining)) if limit > 0 => {
            remaining > 0 && remaining as f64 <= limit as f64 * LOW_VOLUME_RATIO
        }
        _ => false,
    }
}

fn classify_state(
    status: Option<UserStatus>,
    expire_at: Option<i64>,
    data_limit: Option<i64>,
    remaining: Option<i64>,
    now: i64,
) -> ServiceState {
    if status == Some(UserStatus::Disabled) {
        return ServiceState::Disabled;
    }
    let unlimited = data_limit.is_some_and(|limit| limit <= 0);
    let expired = expire_at.is_some_and(|at| at <= now) || status == Some(UserStatus::Expired);
    let limited =
        (!unlimited && remaining.is_some_and(|left| left <= 0)) || status == Some(UserStatus::Limited);
    match (expired, limited, status) {
        (true, true, _) => ServiceState::ExpiredLimited,
        (true, false, _) => ServiceState::Expired,
        (false, true, _) => ServiceState::Limited,
        (_, _, Some(UserStatus::OnHold)) => ServiceState::OnHold,
        (_, _, Some(UserStatus::Active)) => ServiceState::Active,
        _ => ServiceState::Unknown,
    }
}

pub fn build_service_card(service: &Service, panel: Option<&Panels>, now: i64) -> ServiceSnapshot {
    let expire_at = service.expiration_time.filter(|at| *at != 0);
    let state = match expire_at {
        Some(at) if at <= now => ServiceState::Expired,
        _ => ServiceState::Active,
    };
    ServiceSnapshot {
        code: service.code,
        config_name: service.username.clone(),
        panel_name: panel
            .map(|panel| panel.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| text("unknown_panel")),
        panel_code: service.in_panel,
        owner_id: service.id,
        is_test: service.is_test == Some(true),
        state,
        panel_available: false,
        panel_error: None,
        expire_at,
        data_limit_bytes: None,
        used_bytes: None,
        remaining_bytes: None,
        online_at: None,
        expiring_soon: state == ServiceState::Active && is_expiring_soon(expire_at, now),
        low_volume: false,
        can_renew: false,
        can_buy_volume: false,
    }
}

fn unread_snapshot(card: ServiceSnapshot, error: PanelReadError) -> ServiceSnapshot {
    ServiceSnapshot {
        state: ServiceState::Unknown,
        panel_error: Some(error),
        expiring_soon: false,
        ..card
    }
}

fn live_snapshot(card: ServiceSnapshot, user: &UserResponse, now: i64) -> ServiceSnapshot {
    let expire_at = user
        .expire
        .as_ref()
        .filter(|expire| !matches!(expire, DateTimeOrInt::Int(0)))
        .map(DateTimeOrInt::timestamp);
    let data_limit = user.data_limit;
    let remaining = data_limit
        .filter(|limit| *limit > 0)
        .map(|limit| limit.saturating_sub(user.used_traffic).max(0));
    let state = classify_state(Some(user.status), expire_at, data_limit, remaining, now);
    ServiceSnapshot {
        state,
        panel_available: true,
        panel_error: None,
        expire_at,
        data_limit_bytes: data_limit,
        used_bytes: Some(user.used_traffic),
        remaining_bytes: remaining,
        online_at: user.online_at.as_ref().map(|at| at.timestamp()),
        expiring_soon: state.is_usable() && is_expiring_soon(expire_at, now),
        low_volume: state.is_usable() && is_low_volume(data_limit, remaining),
        ..card
    }
}

fn action_flags(service: &Service, panel: Option<&Panels>, settings: Option<&Settings>) -> (bool, bool) {
    let (Some(panel), Some(settings)) = (panel, settings) else {
        return (false, false);
    };
    if service.is_test == Some(true) {
        return (false, false);
    }
    (
        settings.flag("tamdid_mode") && panel_button_enabled(panel, "btn_tamdid"),
        settings.flag("upg_mode") && panel_button_enabled(panel, "btn_hajm") && panel_has_volume_plans(panel),
    )
}

async fn uses_fair_usage_plan(ctx: &Ctx, service: &Service) -> bool {
    let (Some(size), Some(panel_code)) = (service.package_size.filter(|size| *size > 0), service.in_panel)
    else {
        return false;
    };
    plans::get_plan_by_volume_for_display(&ctx.app.db, size as f64 / BYTES_PER_GB, panel_code)
        .await
        .is_some_and(|plan| FAIR_USAGE_PLAN_TYPES.contains(&plan.plan_type.as_str()))
}

async fn within<T>(limit: Duration, call: impl Future<Output = PanelResult<T>>) -> Result<T, PanelReadError> {
    match tokio::time::timeout(limit, call).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => {
            tracing::warn!("support snapshot: panel read failed: {err}");
            Err(match err.status() {
                Some(404) => PanelReadError::NotInPanel,
                _ => PanelReadError::Unreachable,
            })
        }
        Err(_) => {
            tracing::warn!("support snapshot: panel read timed out");
            Err(PanelReadError::Unreachable)
        }
    }
}

async fn read_panel_user(service: &Service, panel: Option<&Panels>) -> Result<UserResponse, PanelReadError> {
    let panel = panel.ok_or(PanelReadError::PanelMissing)?;
    let userid = service
        .panel_userid
        .filter(|id| *id != 0)
        .ok_or(PanelReadError::UseridMissing)?;
    let api = panel_api(panel).map_err(|_| PanelReadError::Unreachable)?;
    within(SNAPSHOT_TIMEOUT, api.get_user_by_id(userid)).await
}

pub async fn load_service_snapshot(ctx: &Ctx, service: &Service) -> ServiceSnapshot {
    let db = &ctx.app.db;
    let panel = match service.in_panel {
        Some(code) => panels_repo::get_panel_by_code(db, code)
            .await
            .unwrap_or_else(|err| {
                tracing::error!("support snapshot: cannot read panel {code}: {err}");
                None
            }),
        None => None,
    };
    let settings = settings_repo::get_settings(db).await;
    let (can_renew, mut can_buy_volume) = action_flags(service, panel.as_ref(), settings.as_deref());
    if can_buy_volume && uses_fair_usage_plan(ctx, service).await {
        can_buy_volume = false;
    }

    let now = now_secs();
    let card = ServiceSnapshot {
        can_renew,
        can_buy_volume,
        ..build_service_card(service, panel.as_ref(), now)
    };
    match read_panel_user(service, panel.as_ref()).await {
        Ok(user) => live_snapshot(card, &user, now),
        Err(error) => unread_snapshot(card, error),
    }
}

pub async fn load_services_overview(ctx: &Ctx, user_id: i64) -> ServicesOverview {
    let db = &ctx.app.db;
    let panels = panels_repo::get_all_panels(db).await.unwrap_or_else(|err| {
        tracing::error!("support overview: cannot read the panels: {err}");
        Vec::new()
    });
    let by_code: HashMap<i64, &Panels> = panels.iter().map(|panel| (panel.code, panel)).collect();
    let now = now_secs();
    let cards = services::get_services_reverse(db, user_id)
        .await
        .iter()
        .map(|service| {
            let panel = service.in_panel.and_then(|code| by_code.get(&code).copied());
            build_service_card(service, panel, now)
        })
        .collect();
    ServicesOverview { cards }
}

async fn read_panel_users(panel: &Panels, ids: Vec<i64>) -> Option<HashMap<i64, UserResponse>> {
    let api = panel_api(panel).ok()?;
    let params = GetUsersParams {
        limit: Some(ids.len() as i64),
        ids: Some(ids),
        ..GetUsersParams::default()
    };
    let response = within(STATES_TIMEOUT, api.get_users(&params)).await.ok()?;
    Some(response.users.into_iter().map(|user| (user.id, user)).collect())
}

pub async fn load_service_states(services: &[Service], panels: &[Panels]) -> Vec<ServiceSnapshot> {
    let now = now_secs();
    let by_code: HashMap<i64, &Panels> = panels.iter().map(|panel| (panel.code, panel)).collect();
    let panel_of = |service: &Service| service.in_panel.and_then(|code| by_code.get(&code).copied());
    let reads = panels.iter().filter_map(|panel| {
        let mut seen = HashSet::new();
        let ids: Vec<i64> = services
            .iter()
            .filter(|service| service.in_panel == Some(panel.code))
            .filter_map(|service| service.panel_userid)
            .filter(|id| seen.insert(*id))
            .collect();
        (!ids.is_empty()).then_some(async move { (panel.code, read_panel_users(panel, ids).await) })
    });
    let users: HashMap<i64, HashMap<i64, UserResponse>> = join_all(reads)
        .await
        .into_iter()
        .filter_map(|(code, users)| Some((code, users?)))
        .collect();
    services
        .iter()
        .map(|service| {
            let card = build_service_card(service, panel_of(service), now);
            let user = service
                .in_panel
                .and_then(|code| users.get(&code))
                .zip(service.panel_userid)
                .and_then(|(users, id)| users.get(&id));
            match user {
                Some(user) => live_snapshot(card, user, now),
                None => card,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const NOW: i64 = 1_780_315_200;
    const DAY: i64 = 86_400;
    const GB: i64 = 1024 * 1024 * 1024;

    fn service(expiration_time: Option<i64>) -> Service {
        Service {
            code: 1234,
            username: "ali_1".into(),
            enable: true,
            in_panel: Some(7),
            panel_userid: Some(99),
            id: Some(555),
            package_size: Some(30 * GB),
            expiration_time,
            is_test: Some(false),
            period_start: None,
            createtime: None,
            warning: 0,
            warning_time: None,
            low_volume_notified: false,
            expire_notified: false,
            data_limit_reset_strategy: "no_reset".into(),
            ip_limit: 0,
        }
    }

    fn panel_user(overrides: Value) -> UserResponse {
        let mut user = json!({
            "id": 99,
            "username": "ali_1",
            "status": "active",
            "expire": NOW + 20 * DAY,
            "data_limit": 30 * GB,
            "used_traffic": 10 * GB,
            "created_at": "2026-01-01T00:00:00Z",
        });
        for (key, value) in overrides.as_object().expect("an object") {
            user[key] = value.clone();
        }
        serde_json::from_value(user).expect("a panel user")
    }

    fn live(overrides: Value) -> ServiceSnapshot {
        let card = build_service_card(&service(Some(NOW + 20 * DAY)), None, NOW);
        live_snapshot(card, &panel_user(overrides), NOW)
    }

    #[test]
    fn states_follow_the_panel_status_and_the_numbers() {
        let cases = [
            (json!({}), ServiceState::Active),
            (json!({"expire": NOW - 60}), ServiceState::Expired),
            (json!({"used_traffic": 30 * GB}), ServiceState::Limited),
            (
                json!({"expire": NOW - DAY, "used_traffic": 30 * GB}),
                ServiceState::ExpiredLimited,
            ),
            (
                json!({"status": "limited", "expire": NOW - DAY}),
                ServiceState::ExpiredLimited,
            ),
            (
                json!({"status": "disabled", "expire": NOW - DAY}),
                ServiceState::Disabled,
            ),
            (json!({"status": "on_hold"}), ServiceState::OnHold),
            (json!({"data_limit": 0}), ServiceState::Active),
        ];
        for (overrides, expected) in cases {
            assert_eq!(live(overrides.clone()).state, expected, "{overrides}");
        }
    }

    #[test]
    fn live_values_replace_the_stored_ones() {
        let snapshot = live(json!({}));
        assert!(snapshot.panel_available);
        assert_eq!(snapshot.remaining_bytes, Some(20 * GB));
        assert_eq!(snapshot.used_bytes, Some(10 * GB));
        assert!(!snapshot.low_volume && !snapshot.expiring_soon);

        let low = live(json!({"used_traffic": 28 * GB}));
        assert!(low.low_volume);
        assert_eq!(service_warnings(&low).len(), 1);

        let unlimited = live(json!({"data_limit": 0}));
        assert!(unlimited.unlimited());
        assert_eq!(unlimited.remaining_bytes, None);
    }

    #[test]
    fn an_unlimited_expiry_on_the_panel_beats_a_stale_stored_one() {
        for expire in [json!(null), json!(0)] {
            let card = build_service_card(&service(Some(NOW - DAY)), None, NOW);
            let snapshot = live_snapshot(card, &panel_user(json!({"expire": expire})), NOW);
            assert_eq!(snapshot.state, ServiceState::Active);
            assert_eq!(snapshot.expire_at, None);
        }
    }

    #[test]
    fn cards_use_the_stored_expiry() {
        let expired = build_service_card(&service(Some(NOW - DAY)), None, NOW);
        assert_eq!(expired.state, ServiceState::Expired);

        let soon = build_service_card(&service(Some(NOW + 2 * DAY)), None, NOW);
        assert_eq!(soon.state, ServiceState::Active);
        assert!(soon.expiring_soon);
        assert_eq!(card_state_text(&soon), text("short_expiring_soon"));

        for expiration in [None, Some(0)] {
            let endless = build_service_card(&service(expiration), None, NOW);
            assert_eq!(endless.state, ServiceState::Active);
            assert_eq!(endless.expire_at, None);
        }
    }

    #[test]
    fn a_failed_read_keeps_the_stored_expiry() {
        let card = build_service_card(&service(Some(NOW + DAY)), None, NOW);
        let snapshot = unread_snapshot(card, PanelReadError::Unreachable);
        assert_eq!(snapshot.state, ServiceState::Unknown);
        assert_eq!(snapshot.expire_at, Some(NOW + DAY));
        assert!(!snapshot.panel_available);
    }

    #[test]
    fn only_the_owner_matches() {
        assert!(service_belongs_to(&service(None), 555));
        assert!(!service_belongs_to(&service(None), 556));
    }
}
