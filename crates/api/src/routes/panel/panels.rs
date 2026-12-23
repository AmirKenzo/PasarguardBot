use pgb_core::i18n::{fa, fa_with};
use std::future::Future;
use std::time::Instant;

use axum::extract::State;
use pgb_domain::crypto::encrypt_data;
use pgb_domain::models::Panels;
use pgb_domain::repo::{keyboards, panels as panel_repo, secrets};
use pgb_panel::PanelType;
use pgb_panel::auth::{TokenError, verify_panel_password, verify_panel_token};
use pgb_services::panels::Panel;
use pgb_services::panels::auth::{authenticator, missing_permissions_text, refresh_panel_cookie};
use pgb_services::panels::config_import;
use pgb_services::panels::groups::AUTH_API_KEY;
use pgb_services::panels::webhooks::{has_own_webhook, webhook_url};
use serde_json::{Map, Value, json};

use crate::Json;
use crate::auth::panel::{self, PanelActor, PanelAuthError, authenticate_admin};
use crate::error::{ApiError, ApiResult};
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest, page_meta};
use crate::models::panel::panel_options::{
    DEFAULT_PANEL_OPTION_FIELDS, PANEL_OPTION_FIELDS, PanelOptionRow, PanelOptionsRequest,
    PanelOptionsResponse,
};
use crate::models::panel::panels::{
    AUTH_TYPES, BUTTON_STYLES, PanelButtonSettingsPayload, PanelButtonStyleResponse,
    PanelButtonStyleSaveRequest, PanelCodeRequest, PanelConfigImportApproveRequest, PanelConfigImportRequest,
    PanelConfigImportResponse, PanelConfigImportRow, PanelCustomBuySettingsPayload, PanelGroupOption,
    PanelGroupsResponse, PanelListResponse, PanelRenewalSettingsPayload, PanelResellerButtonSettingsPayload,
    PanelResellerCapacitySettingsPayload, PanelRow, PanelSalesSettingsPayload, PanelSaveRequest,
    PanelSettingsResponse, PanelSettingsSaveRequest, PanelStatusResponse, PanelSubscriptionSettingsPayload,
    PanelTestResponse, PanelTimeUpgradePlanPayload, PanelTrialSettingsPayload, PanelVolumeUpgradePlanPayload,
    SettingsPayload, coerce,
};
use crate::panel_ops::users::panel_settings::{self as settings, FeaturePatch};
use crate::panel_ops::users::{self as ops, audit_record, detail, queries};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;

const CONFIG_IMPORT_PAGE_SIZE: usize = 20;
const PLACEHOLDER_USERNAME: &str = "-";

fn panel_display_keyboard_key(panel_code: i64) -> String {
    format!("in.panel.display:{panel_code}")
}

pub fn router() -> Router {
    Router::new()
        .post("/panel/panels", list_panels)
        .post("/panel/panels/options", panel_options)
        .post("/panel/panels/save", save_panel)
        .post("/panel/panels/test", test_panel)
        .post("/panel/panels/delete", delete_panel)
        .post("/panel/panels/settings", get_panel_settings)
        .post("/panel/panels/settings/save", save_panel_settings)
        .post("/panel/panels/config-import", get_config_import)
        .post("/panel/panels/config-import/approve", approve_config_import)
        .post("/panel/panels/config-import/stop", stop_config_import)
        .post("/panel/panels/status", get_panel_status)
        .post("/panel/panels/groups", get_panel_groups)
        .post("/panel/panels/button-style", get_panel_button_style)
        .post("/panel/panels/button-style/save", save_panel_button_style)
}

// Responses with a required `code` cannot be built as a plain failure, so any
// auth or handler error surfaces as a server error.
async fn run_strict<T, F, Fut>(
    state: &ApiState,
    caller: &Caller,
    credentials: &PanelRequest,
    handler: F,
) -> ApiResult<T>
where
    F: FnOnce(PanelActor) -> Fut,
    Fut: Future<Output = anyhow::Result<T>>,
{
    let actor = match authenticate_admin(
        state,
        caller,
        credentials.init_data.as_deref(),
        credentials.session_token.as_deref(),
    )
    .await
    {
        Ok(actor) => actor,
        Err(PanelAuthError::Rejected { message, .. }) => {
            return Err(ApiError::internal(anyhow::anyhow!(
                "panel response cannot carry the auth error: {message}"
            )));
        }
        Err(PanelAuthError::Internal(err)) => return Err(ApiError::Internal(err)),
    };
    let user_id = actor.user_id;
    handler(actor).await.map_err(|err| {
        tracing::error!("panel: request failed for admin {user_id}: {err:#}");
        ApiError::Internal(err)
    })
}

async fn verify(
    state: &ApiState,
    kind: PanelType,
    base_url: &str,
    auth_type: &str,
    username: &str,
    secret: &str,
) -> Result<String, String> {
    let http = authenticator(state).http().clone();
    let result = if auth_type == AUTH_API_KEY {
        verify_panel_token(http, kind, base_url, secret)
            .await
            .map(|_| secret.trim().to_string())
    } else {
        verify_panel_password(http, base_url, username, secret)
            .await
            .map(|(_, token)| token.expose().to_string())
            .map_err(TokenError::from)
    };
    result.map_err(|err| match err {
        TokenError::Panel(err) => {
            tracing::warn!("panel credentials rejected by {base_url}: {err}");
            fa("api_panels.connect_failed").to_string()
        }
        TokenError::MissingPermissions(missing) => missing_permissions_text(kind, &missing),
    })
}

async fn list_panels(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelListResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload, |_| async move {
        let panels = queries::list_panels(state).await?;
        let rows = panels
            .iter()
            .map(|panel| PanelRow {
                code: panel.code,
                name: panel.name.clone(),
                base_url: panel.base_url.clone(),
                tunnel_url: panel.tunnel_url.clone(),
                username: Some(panel.username.clone()),
                panel_type: panel.kind().as_str().to_string(),
                auth_type: panel.auth_type.clone(),
                enable: panel.enable.unwrap_or(false),
                test_enabled: settings::panel_test_flag(panel),
                test_volume_gb: settings::panel_test_volume_gb(panel),
                test_duration_days: settings::panel_test_duration_days(panel),
            })
            .collect();
        Ok(PanelListResponse {
            panels: rows,
            ..PanelListResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn panel_options(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelOptionsRequest>,
) -> ApiResult<Json<PanelOptionsResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let mut fields: Vec<String> = Vec::new();
        for field in &payload.fields {
            if PANEL_OPTION_FIELDS.contains(&field.as_str()) && !fields.contains(field) {
                fields.push(field.clone());
            }
        }
        if fields.is_empty() {
            fields = DEFAULT_PANEL_OPTION_FIELDS
                .iter()
                .map(|field| field.to_string())
                .collect();
        }
        let (rows, total) =
            queries::list_panel_options(state, &fields, payload.q.trim(), payload.page, payload.limit)
                .await?;
        let mut panels = Vec::with_capacity(rows.len());
        for row in &rows {
            panels.push(
                PanelOptionRow::from_values(row)
                    .ok_or_else(|| anyhow::anyhow!("panel option row has no code"))?,
            );
        }
        Ok(PanelOptionsResponse {
            panels,
            meta: page_meta(total, payload.page, payload.limit),
            ..PanelOptionsResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

fn clipped(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

async fn save_panel(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        let existing = match payload.code {
            Some(code) => match queries::get_panel(state, code).await? {
                Some(panel) => Some(panel),
                None => return Ok(ActionResponse::failure(fa("api_common.panel_code_not_found"))),
            },
            None => None,
        };
        let kind = match &existing {
            Some(panel) => panel.kind(),
            None => PanelType::parse(&payload.panel_type).unwrap_or_default(),
        };
        let auth_type = if !kind.supports_password_login() {
            AUTH_API_KEY
        } else if AUTH_TYPES.contains(&payload.auth_type.as_str()) {
            payload.auth_type.as_str()
        } else {
            "password"
        };
        let name = clipped(payload.name.trim(), 50);
        let base_url = clipped(payload.base_url.trim().trim_end_matches('/'), 255);
        let username = payload.username.trim();
        let secret = payload.secret.trim();
        let tunnel_url = Some(payload.tunnel_url.trim().to_string()).filter(|url| !url.is_empty());
        if name.is_empty() || base_url.is_empty() {
            return Ok(ActionResponse::failure(fa("api_panels.name_and_url_required")));
        }
        let crypto_key = || secrets::get_crypto_key().map_err(anyhow::Error::from);

        let Some(panel) = existing else {
            if secret.is_empty() {
                return Ok(ActionResponse::failure(fa("api_panels.password_or_key_required")));
            }
            let cookie = match verify(state, kind, &base_url, auth_type, username, secret).await {
                Ok(cookie) => cookie,
                Err(message) => return Ok(ActionResponse::failure(message)),
            };
            let panels = queries::list_panels(state).await?;
            let new_code = panels.iter().map(|panel| panel.code).max().unwrap_or(0) + 1;
            let stored_username = clipped(
                if username.is_empty() {
                    PLACEHOLDER_USERNAME
                } else {
                    username
                },
                50,
            );
            panel_repo::add_panel(
                &state.app.db,
                new_code,
                &name,
                Some(payload.enable),
                &base_url,
                &stored_username,
                &encrypt_data(secret, &crypto_key()?),
                &cookie,
                tunnel_url.as_deref(),
                None,
                None,
                auth_type,
                kind,
            )
            .await?;
            panel_repo::update_panel(
                &state.app.db,
                new_code,
                vec![
                    ("test_enabled", json!(payload.test_enabled)),
                    ("test_volume_gb", json!(payload.test_volume_gb)),
                    ("test_duration_days", json!(payload.test_duration_days)),
                ],
            )
            .await?;
            audit_record(
                state,
                &actor,
                "panel_create",
                Some("panel"),
                Some(new_code.to_string()),
                detail(vec![
                    ("name", json!(name)),
                    ("base_url", json!(base_url)),
                    ("panel_type", json!(kind.as_str())),
                    ("auth_type", json!(auth_type)),
                ]),
            )
            .await;
            return Ok(ActionResponse {
                message: Some(fa("api_panels.added").into()),
                ..ActionResponse::default()
            });
        };

        let code = panel.code;
        let stored_username = clipped(
            if !username.is_empty() {
                username
            } else if !panel.username.is_empty() {
                &panel.username
            } else {
                PLACEHOLDER_USERNAME
            },
            50,
        );
        let mut values: Vec<(&str, Value)> = vec![
            ("name", json!(name)),
            ("base_url", json!(base_url)),
            ("tunnel_url", json!(tunnel_url)),
            ("enable", json!(payload.enable)),
            ("auth_type", json!(auth_type)),
            ("username", json!(stored_username)),
            ("test_enabled", json!(payload.test_enabled)),
            ("test_volume_gb", json!(payload.test_volume_gb)),
            ("test_duration_days", json!(payload.test_duration_days)),
        ];
        if !secret.is_empty() {
            let cookie = match verify(state, kind, &base_url, auth_type, &stored_username, secret).await {
                Ok(cookie) => cookie,
                Err(message) => return Ok(ActionResponse::failure(message)),
            };
            values.push(("password", json!(encrypt_data(secret, &crypto_key()?))));
            values.push(("cookie", json!(cookie)));
        }
        ops::upsert_panel(state, &actor, code, values).await?;
        Ok(ActionResponse {
            message: Some(fa("api_panels.updated").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn test_panel(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCodeRequest>,
) -> ApiResult<Json<PanelTestResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let Some(row) = queries::get_panel(state, payload.code).await? else {
            return Ok(PanelTestResponse::failure(fa("api_common.panel_code_not_found")));
        };
        let mut panel = Panel::new(row);
        let started = Instant::now();
        if let Err(err) = authenticator(state).fetch_groups(&mut panel.auth).await {
            tracing::warn!("panel {} connection test failed: {err}", payload.code);
            return Ok(PanelTestResponse::failure(fa("api_panels.test_failed")));
        }
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        Ok(PanelTestResponse {
            message: Some(fa("api_panels.test_ok").into()),
            latency_ms: Some(pgb_domain::pyfmt::py_round_ndigits(elapsed, 1)),
            ..PanelTestResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn delete_panel(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCodeRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        if !ops::delete_panel(state, &actor, payload.code).await? {
            return Ok(ActionResponse::failure(fa("api_common.panel_code_not_found")));
        }
        Ok(ActionResponse {
            message: Some(fa("api_panels.deleted").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

fn not_found_settings(code: i64) -> PanelSettingsResponse {
    PanelSettingsResponse {
        code,
        ..PanelSettingsResponse::failure(fa("api_common.panel_code_not_found"))
    }
}

async fn settings_response(
    state: &ApiState,
    panel: &Panels,
    code: i64,
) -> anyhow::Result<PanelSettingsResponse> {
    let mut subscription = Map::new();
    subscription.insert(
        "default_group_ids".into(),
        json!(settings::panel_default_group_ids(panel)),
    );
    subscription.insert("user_limit".into(), json!(settings::panel_user_limit(panel)));
    subscription.insert("display_mode".into(), json!(settings::panel_display_mode(panel)));
    subscription.insert(
        "node_prefixes".into(),
        json!(settings::panel_node_prefixes(panel)),
    );
    subscription.insert(
        "show_prefixes_in_locations".into(),
        json!(settings::panel_show_prefixes_in_locations(panel)),
    );
    subscription.insert(
        "locations_mode".into(),
        json!(settings::panel_locations_mode(panel)),
    );
    subscription.insert(
        "locations_text".into(),
        json!(settings::get_manual_locations_text(state, panel).await),
    );
    subscription.insert(
        "link_mode".into(),
        json!(settings::panel_subscription_link_mode(panel)),
    );
    subscription.insert(
        "single_config_link_indexes".into(),
        json!(settings::panel_single_config_link_indexes(panel)),
    );
    subscription.insert(
        "admin_login_path".into(),
        json!(settings::panel_admin_login_path(panel)),
    );
    let mut trial = Map::new();
    trial.insert("enabled".into(), json!(settings::panel_test_flag(panel)));
    trial.insert("volume_gb".into(), json!(settings::panel_test_volume_gb(panel)));
    trial.insert(
        "duration_days".into(),
        json!(settings::panel_test_duration_days(panel)),
    );
    let mut renewal = settings::renewal_settings(panel);
    renewal.insert(
        "expired_grace_days".into(),
        json!(settings::panel_expired_grace_days(panel)),
    );

    let mut volume_plans = Vec::new();
    for plan in settings::panel_volume_plans(panel) {
        volume_plans.push(PanelVolumeUpgradePlanPayload {
            id: Some(coerce(&plan["id"])?),
            storage_gb: coerce(&plan["storage_gb"])?,
            price: coerce(&plan["price"])?,
        });
    }
    let mut time_plans = Vec::new();
    for plan in settings::panel_time_plans(panel) {
        time_plans.push(PanelTimeUpgradePlanPayload {
            id: Some(coerce(&plan["id"])?),
            duration_days: coerce(&plan["duration_days"])?,
            price: coerce(&plan["price"])?,
        });
    }
    Ok(PanelSettingsResponse {
        code,
        buttons: PanelButtonSettingsPayload::from_map(&settings::button_settings(panel))?,
        subscription: PanelSubscriptionSettingsPayload::from_map(&subscription)?,
        trial: PanelTrialSettingsPayload::from_map(&trial)?,
        renewal: PanelRenewalSettingsPayload::from_map(&renewal)?,
        sales: PanelSalesSettingsPayload::from_map(&settings::panel_sales_settings(panel))?,
        custom_buy: PanelCustomBuySettingsPayload::from_map(&settings::panel_custom_buy_settings(panel))?,
        reseller_capacity: PanelResellerCapacitySettingsPayload::from_map(
            &settings::panel_reseller_capacity_settings(panel),
        )?,
        reseller_buttons: PanelResellerButtonSettingsPayload::from_map(
            &settings::panel_reseller_button_settings(panel),
        )?,
        volume_plans,
        time_plans,
        webhook_supported: panel.kind().supports_webhook(),
        usage_chart_supported: panel.kind().supports_usage_chart(),
        client_list_supported: panel.kind().supports_client_list(),
        node_prefixes_supported: panel.kind().supports_node_prefixes(),
        own_webhook: has_own_webhook(panel),
        webhook_url: webhook_url(&state.ctx().app.config.webapp_url, panel),
        webhook_events: panel
            .kind()
            .webhook_events()
            .iter()
            .map(ToString::to_string)
            .collect(),
        ..PanelSettingsResponse::default()
    })
}

async fn get_panel_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCodeRequest>,
) -> ApiResult<Json<PanelSettingsResponse>> {
    let state = &state;
    let result = run_strict(state, &caller, &payload.auth, |_| async move {
        let Some(panel) = queries::get_panel(state, payload.code).await? else {
            return Ok(not_found_settings(payload.code));
        };
        settings_response(state, &panel, payload.code).await
    })
    .await?;
    Ok(Json(result))
}

async fn save_panel_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelSettingsSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(panel) = queries::get_panel(state, payload.code).await? else {
            return Ok(ActionResponse::failure(fa("api_common.panel_code_not_found")));
        };
        let mut values: Vec<(&str, Value)> = Vec::new();
        let mut locations_text: Option<String> = None;
        if let Some(buttons) = &payload.buttons {
            values.push(("button_settings", Value::Object(buttons.dump())));
        }
        if let Some(subscription) = &payload.subscription {
            let mut dumped = subscription.dump();
            if let Some(raw) = dumped.get("node_prefixes") {
                let prefixes = settings::parse_node_prefixes_value(raw);
                for prefix in &prefixes {
                    if let Some(error) = settings::validate_node_prefix(prefix) {
                        let head: String = prefix.chars().take(40).collect();
                        return Ok(ActionResponse::failure(format!("«{head}»: {error}")));
                    }
                }
                if prefixes.len() > settings::NODE_PREFIXES_MAX_ITEMS {
                    return Ok(ActionResponse::failure(fa_with(
                        "api_panels.too_many_prefixes",
                        &[("limit", &settings::NODE_PREFIXES_MAX_ITEMS)],
                    )));
                }
                dumped.insert("node_prefixes".into(), json!(prefixes));
            }
            locations_text = dumped
                .remove("locations_text")
                .and_then(|value| value.as_str().map(str::to_string));
            if let Some(text) = &locations_text
                && !text.trim().is_empty()
                && let Some(error) = settings::validate_locations_text(text)
            {
                return Ok(ActionResponse::failure(error));
            }
            values.push(("subscription_settings", Value::Object(dumped)));
        }
        if let Some(trial) = &payload.trial {
            values.push(("test_settings", Value::Object(trial.dump())));
        }
        if let Some(renewal) = &payload.renewal {
            values.push(("renewal_settings", Value::Object(renewal.dump())));
        }

        let plans_changed = payload.volume_plans.is_some() || payload.time_plans.is_some();
        if payload.sales.is_some()
            || payload.custom_buy.is_some()
            || payload.reseller_buttons.is_some()
            || plans_changed
        {
            let sales = payload.sales.as_ref().map(SettingsPayload::dump);
            let custom_buy = payload.custom_buy.as_ref().map(SettingsPayload::dump);
            let reseller_buttons = payload.reseller_buttons.as_ref().map(SettingsPayload::dump);
            let volume_plans: Option<Vec<Map<String, Value>>> = payload.volume_plans.as_ref().map(|plans| {
                plans
                    .iter()
                    .map(|plan| {
                        let mut map = Map::new();
                        map.insert("id".into(), json!(plan.id));
                        map.insert("storage_gb".into(), json!(plan.storage_gb));
                        map.insert("price".into(), json!(plan.price));
                        map
                    })
                    .collect()
            });
            let time_plans: Option<Vec<Map<String, Value>>> = payload.time_plans.as_ref().map(|plans| {
                plans
                    .iter()
                    .map(|plan| {
                        let mut map = Map::new();
                        map.insert("id".into(), json!(plan.id));
                        map.insert("duration_days".into(), json!(plan.duration_days));
                        map.insert("price".into(), json!(plan.price));
                        map
                    })
                    .collect()
            });
            let feature = settings::apply_feature_settings_patch(
                &panel,
                FeaturePatch {
                    sales: sales.as_ref(),
                    custom_buy: custom_buy.as_ref(),
                    reseller_buttons: reseller_buttons.as_ref(),
                    volume_plans: volume_plans.as_deref(),
                    time_plans: time_plans.as_deref(),
                },
            );
            values.push(("feature_settings", Value::Object(feature)));
        }

        if let Some(text) = &locations_text {
            settings::save_manual_locations_text(state, payload.code, text).await;
            match values.iter_mut().find(|(key, _)| *key == "subscription_settings") {
                Some((_, Value::Object(map))) => {
                    map.insert("locations".into(), json!([]));
                }
                _ => {
                    let mut map = Map::new();
                    map.insert("locations".into(), json!([]));
                    values.push(("subscription_settings", Value::Object(map)));
                }
            }
        }

        if values.is_empty() {
            return Ok(ActionResponse {
                message: Some(fa("api_common.nothing_to_save").into()),
                ..ActionResponse::default()
            });
        }
        ops::upsert_panel(state, &actor, payload.code, values).await?;
        Ok(ActionResponse {
            message: Some(fa("api_panels.settings_saved").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn importable_panel(state: &ApiState, code: i64) -> anyhow::Result<Option<Panels>> {
    let panel = queries::get_panel(state, code).await?;
    Ok(panel.filter(|panel| panel.kind().supports_config_import()))
}

async fn get_config_import(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelConfigImportRequest>,
) -> ApiResult<Json<PanelConfigImportResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let Some(panel) = importable_panel(state, payload.code).await? else {
            return Ok(PanelConfigImportResponse::failure(fa(
                "api_common.panel_code_not_found",
            )));
        };
        let page = usize::try_from(payload.page).unwrap_or(0);
        let view = match config_import::view(state.ctx(), &panel, page, CONFIG_IMPORT_PAGE_SIZE).await {
            Ok(view) => view,
            Err(err) => {
                tracing::warn!("config import view of panel {} failed: {err:#}", panel.code);
                return Ok(PanelConfigImportResponse::failure(fa(
                    "config_import.panel_failed",
                )));
            }
        };
        let report = view.report;
        Ok(PanelConfigImportResponse {
            enabled: view.enabled,
            total: report.total,
            in_bot: report.in_bot,
            new: view.new,
            waiting: view.waiting,
            without_id: report.without_id,
            bad_id: report.bad_id,
            other_owner: report.other_owner,
            expired: report.expired,
            unusable_name: report.unusable_name,
            last_id: view.last_id,
            page: view.page,
            pages: view.pages,
            rows: view
                .rows
                .into_iter()
                .map(|row| PanelConfigImportRow {
                    username: row.config.username,
                    telegram_id: row.config.telegram_id,
                    approved: row.config.approved,
                    started: row.started,
                    name: row.name,
                })
                .collect(),
            ..PanelConfigImportResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn approve_config_import(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelConfigImportApproveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(panel) = importable_panel(state, payload.code).await? else {
            return Ok(ActionResponse::failure(fa("api_common.panel_code_not_found")));
        };
        let added = match config_import::approve(state.ctx(), &panel, payload.last_id).await {
            Ok(added) => added,
            Err(err) => {
                tracing::warn!("config import of panel {} is tried again: {err:#}", panel.code);
                return Ok(ActionResponse::failure(fa("config_import.panel_failed")));
            }
        };
        audit_record(
            state,
            &actor,
            "panel_config_import_approve",
            Some("panel"),
            Some(panel.code.to_string()),
            detail(vec![("added", json!(added))]),
        )
        .await;
        Ok(ActionResponse {
            message: Some(fa_with("config_import.approved", &[("count", &added)])),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn stop_config_import(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCodeRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(panel) = importable_panel(state, payload.code).await? else {
            return Ok(ActionResponse::failure(fa("api_common.panel_code_not_found")));
        };
        config_import::stop(state.ctx(), panel.code).await?;
        audit_record(
            state,
            &actor,
            "panel_config_import_stop",
            Some("panel"),
            Some(panel.code.to_string()),
            None,
        )
        .await;
        Ok(ActionResponse {
            message: Some(fa("config_import.stopped").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn fetch_stats(
    state: &ApiState,
    panel: &Panel,
    result: &mut PanelStatusResponse,
) -> anyhow::Result<()> {
    let client = authenticator(state).client(&panel.auth);
    let admin = (!panel.uses_api_key()).then(|| panel.row.username.clone());
    let stats = client.get_system_stats(admin.as_deref()).await?;
    result.version = Some(stats.version);
    result.mem_total = stats.mem_total.map(|bytes| bytes as f64);
    result.mem_used = stats.mem_used.map(|bytes| bytes as f64);
    result.cpu_cores = stats.cpu_cores;
    result.cpu_usage = stats.cpu_usage;
    result.total_user = Some(stats.total_user);
    result.online_users = Some(stats.online_users);
    result.active_users = Some(stats.active_users);
    result.on_hold_users = Some(stats.on_hold_users);
    result.disabled_users = Some(stats.disabled_users);
    result.expired_users = Some(stats.expired_users);
    result.limited_users = Some(stats.limited_users);
    result.incoming_bandwidth = Some(stats.incoming_bandwidth);
    result.outgoing_bandwidth = Some(stats.outgoing_bandwidth);
    Ok(())
}

async fn get_panel_status(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCodeRequest>,
) -> ApiResult<Json<PanelStatusResponse>> {
    let state = &state;
    let result = run_strict(state, &caller, &payload.auth, |_| async move {
        let Some(row) = queries::get_panel(state, payload.code).await? else {
            return Ok(PanelStatusResponse {
                code: payload.code,
                ..PanelStatusResponse::failure(fa("api_common.panel_code_not_found"))
            });
        };
        let mut result = PanelStatusResponse {
            code: row.code,
            name: row.name.clone(),
            enable: row.enable.unwrap_or(false),
            shop_enabled: settings::panel_shop_sale_flag(&row),
            reseller_enabled: settings::panel_reseller_sale_flag(&row),
            panel_type: row.kind().as_str().to_string(),
            auth_type: row.auth_type.clone(),
            base_url: row.base_url.clone(),
            tunnel_url: row.tunnel_url.clone(),
            ..PanelStatusResponse::default()
        };
        let mut panel = Panel::new(row);
        if let Err(err) = fetch_stats(state, &panel, &mut result).await {
            let message = err.to_string();
            if message.contains("401") && !panel.uses_api_key() {
                let retry = async {
                    refresh_panel_cookie(state, &mut panel).await?;
                    fetch_stats(state, &panel, &mut result).await
                }
                .await;
                if let Err(err) = retry {
                    result.status_error = Some(fa_with("api_panels.status_failed", &[("error", &err)]));
                }
            } else {
                result.status_error = Some(fa_with("api_panels.status_failed", &[("error", &message)]));
            }
        }
        Ok(result)
    })
    .await?;
    Ok(Json(result))
}

async fn get_panel_groups(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCodeRequest>,
) -> ApiResult<Json<PanelGroupsResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let Some(row) = queries::get_panel(state, payload.code).await? else {
            return Ok(PanelGroupsResponse::failure(fa(
                "api_common.panel_code_not_found",
            )));
        };
        let mut panel = Panel::new(row);
        let groups = match authenticator(state).fetch_groups(&mut panel.auth).await {
            Ok(groups) => groups,
            Err(err) => {
                tracing::warn!("panel {} groups fetch failed: {err}", payload.code);
                return Ok(PanelGroupsResponse::failure(fa("api_panels.groups_not_loaded")));
            }
        };
        Ok(PanelGroupsResponse {
            groups: groups
                .into_iter()
                .map(|(id, name)| PanelGroupOption { id, name })
                .collect(),
            ..PanelGroupsResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn get_panel_button_style(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCodeRequest>,
) -> ApiResult<Json<PanelButtonStyleResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        if queries::get_panel(state, payload.code).await?.is_none() {
            return Ok(PanelButtonStyleResponse::failure(fa(
                "api_common.panel_code_not_found",
            )));
        }
        let button = keyboards::get_button(&state.app.db, &panel_display_keyboard_key(payload.code)).await;
        Ok(PanelButtonStyleResponse {
            text: button
                .as_ref()
                .map(|button| button.button_text.clone())
                .unwrap_or_default(),
            style: button
                .as_ref()
                .and_then(|button| button.button_style.clone())
                .unwrap_or_default(),
            icon_id: button
                .as_ref()
                .and_then(|button| button.button_icon)
                .map(|icon| icon.to_string()),
            ..PanelButtonStyleResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn save_panel_button_style(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelButtonStyleSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        if queries::get_panel(state, payload.code).await?.is_none() {
            return Ok(ActionResponse::failure(fa("api_common.panel_code_not_found")));
        }
        if let Some(style) = &payload.style
            && !BUTTON_STYLES.contains(&style.as_str())
        {
            return Ok(ActionResponse::failure(fa("api_panels.bad_button_color")));
        }
        let mut icon_id: Option<i64> = None;
        if let Some(raw) = &payload.icon_id {
            let cleaned = raw.trim();
            if !cleaned.is_empty() && !cleaned.chars().all(|c| c.is_ascii_digit()) {
                return Ok(ActionResponse::failure(fa("api_panels.bad_icon_id")));
            }
            if !cleaned.is_empty() {
                icon_id = Some(cleaned.parse::<i64>()?);
            }
        }
        let text = payload.text.as_deref().map(str::trim);
        let ok = keyboards::set_button(
            &state.app.db,
            &panel_display_keyboard_key(payload.code),
            keyboards::ButtonUpdate {
                button_text: text,
                description: None,
                button_style: payload.style.as_deref(),
                button_icon: icon_id,
                clear_icon: payload.clear_icon,
            },
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_panels.button_style_not_saved")));
        }
        Ok(ActionResponse {
            message: Some(fa("api_panels.button_style_saved").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}
