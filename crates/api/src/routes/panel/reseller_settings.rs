use pgb_core::i18n::{fa, fa_with};
use std::collections::HashMap;

use axum::extract::State;
use pgb_domain::db::json_truthy;
use pgb_domain::models::{Panels, Settings};
use pgb_domain::repo::settings as settings_repo;
use pgb_services::reseller::expiry_reminder;
use serde_json::{Map, Value};

use crate::auth::panel;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::resellers::{
    PanelResellerButtons, PanelResellerGlobalSettings, PanelResellerPanelSettings,
    PanelResellerSettingsResponse, PanelResellerSettingsSaveRequest,
};
use crate::panel_ops::resellers::panel_settings::{
    apply_reseller_patch, panel_reseller_button_settings, panel_reseller_capacity_settings,
    panel_reseller_sale_flag,
};
use crate::panel_ops::resellers::{audit, mutations, queries};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

pub fn router() -> Router {
    Router::new()
        .post("/panel/resellers/settings", read_reseller_settings)
        .post("/panel/resellers/settings/save", save_reseller_settings)
}

fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.trunc() as i64)
        }),
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn stored(setting: Option<&Settings>, key: &str, default: Value) -> Value {
    setting
        .and_then(|setting| setting.get(key))
        .filter(|value| !value.is_null())
        .unwrap_or(default)
}

fn clamp(value: &Value, default: i64, low: i64, high: i64) -> i64 {
    as_int(value).map_or(default, |number| number.clamp(low, high))
}

fn global_settings(setting: Option<&Settings>) -> PanelResellerGlobalSettings {
    PanelResellerGlobalSettings {
        sale_mode: json_truthy(&stored(setting, "reseller_sale_mode", false.into())),
        min_wallet_balance: clamp(
            &stored(setting, "reseller_min_wallet_balance", 100_000.into()),
            0,
            0,
            1_000_000_000_000,
        ),
        grace_days: clamp(&stored(setting, "reseller_grace_days", 7.into()), 7, 1, 365),
        low_balance_hours: clamp(
            &stored(setting, "reseller_low_balance_hours", 6.into()),
            6,
            1,
            720,
        ),
        usage_debt: json_truthy(&stored(setting, "reseller_usage_debt", true.into())),
        expiry_reminder: json_truthy(&stored(setting, expiry_reminder::ENABLED_KEY, true.into())),
        expiry_reminder_days: Some(expiry_reminder::stored_days(
            setting
                .and_then(|setting| setting.get(expiry_reminder::DAYS_KEY))
                .as_ref(),
        )),
    }
}

fn flag(buttons: &Map<String, Value>, key: &str) -> bool {
    buttons.get(key).is_none_or(json_truthy)
}

fn panel_settings(panel: &Panels) -> PanelResellerPanelSettings {
    let (capacity_enabled, capacity_price) = panel_reseller_capacity_settings(panel);
    let buttons = panel_reseller_button_settings(panel);
    PanelResellerPanelSettings {
        code: panel.code,
        name: panel.name.clone(),
        enable: panel.enable.unwrap_or(false),
        sale_enabled: panel_reseller_sale_flag(panel),
        capacity_enabled,
        capacity_price_per_user: capacity_price,
        buttons: PanelResellerButtons {
            credentials: flag(&buttons, "credentials"),
            change_password: flag(&buttons, "change_password"),
            toggle_status: flag(&buttons, "toggle_status"),
            usage_report: flag(&buttons, "usage_report"),
            usage_cap: flag(&buttons, "usage_cap"),
            buy_user_capacity: flag(&buttons, "buy_user_capacity"),
            extra_days: Some(flag(&buttons, "extra_days")),
            extra_volume: Some(flag(&buttons, "extra_volume")),
            delete: flag(&buttons, "delete"),
        },
    }
}

fn button_patch(buttons: &PanelResellerButtons) -> Map<String, Value> {
    let mut patch = Map::new();
    patch.insert("credentials".into(), buttons.credentials.into());
    patch.insert("change_password".into(), buttons.change_password.into());
    patch.insert("toggle_status".into(), buttons.toggle_status.into());
    patch.insert("usage_report".into(), buttons.usage_report.into());
    patch.insert("usage_cap".into(), buttons.usage_cap.into());
    patch.insert("buy_user_capacity".into(), buttons.buy_user_capacity.into());
    if let Some(value) = buttons.extra_days {
        patch.insert("extra_days".into(), value.into());
    }
    if let Some(value) = buttons.extra_volume {
        patch.insert("extra_volume".into(), value.into());
    }
    patch.insert("delete".into(), buttons.delete.into());
    patch
}

async fn read_reseller_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelResellerSettingsResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload, |_| async move {
        let db = &state.app.db;
        let setting = settings_repo::get_settings(db).await;
        let panels = queries::list_panels(db).await?;
        Ok(PanelResellerSettingsResponse {
            settings: global_settings(setting.as_deref()),
            panels: panels.iter().map(panel_settings).collect(),
            ..PanelResellerSettingsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn save_reseller_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelResellerSettingsSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let db = &state.app.db;
        let items = payload.panels.as_deref().unwrap_or(&[]);
        let mut known: HashMap<i64, Panels> = HashMap::new();
        if !items.is_empty() {
            known = queries::list_panels(db)
                .await?
                .into_iter()
                .map(|panel| (panel.code, panel))
                .collect();
            if let Some(missing) = items.iter().find(|item| !known.contains_key(&item.code)) {
                return Ok(ActionResponse::failure(fa_with(
                    "api_resellers.panel_code_missing",
                    &[("code", &missing.code)],
                )));
            }
        }

        if let Some(settings) = &payload.settings {
            let mut updates: Vec<(&str, Value)> = vec![
                ("reseller_sale_mode", settings.sale_mode.into()),
                ("reseller_min_wallet_balance", settings.min_wallet_balance.into()),
                ("reseller_grace_days", settings.grace_days.into()),
                ("reseller_low_balance_hours", settings.low_balance_hours.into()),
                ("reseller_usage_debt", settings.usage_debt.into()),
                (expiry_reminder::ENABLED_KEY, settings.expiry_reminder.into()),
            ];
            if let Some(days) = &settings.expiry_reminder_days {
                let days = expiry_reminder::normalize_days(days.iter().copied());
                updates.push((expiry_reminder::DAYS_KEY, days.into()));
            }
            match settings_repo::get_settings(db).await {
                None => {
                    settings_repo::add_setting(db, &updates).await;
                }
                Some(current) => {
                    settings_repo::update_setting(db, current.id, &updates).await;
                }
            }
            let detail: Map<String, Value> = updates
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect();
            audit::record(
                db,
                &actor,
                "reseller_settings_update",
                Some("settings"),
                None,
                Some(detail),
            )
            .await;
        }

        for item in items {
            let Some(panel) = known.get(&item.code) else {
                continue;
            };
            let feature = apply_reseller_patch(panel, item.sale_enabled, &button_patch(&item.buttons));
            mutations::update_panel_feature_settings(db, &actor, item.code, feature).await?;
        }

        if payload.settings.is_none() && items.is_empty() {
            return Ok(ActionResponse {
                message: Some(fa("api_common.nothing_to_save").into()),
                ..ActionResponse::default()
            });
        }
        Ok(ActionResponse {
            message: Some(fa("api_resellers.settings_saved").into()),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}
