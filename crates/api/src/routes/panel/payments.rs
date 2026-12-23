use pgb_core::i18n::{fa, fa_with};
use std::time::Instant;

use axum::extract::State;
use pgb_domain::db::{SqlValue, json_truthy};
use pgb_domain::format::periods::tehran_day_start;
use pgb_domain::models::Settings;
use pgb_domain::models::consts::secrets::SECRET_SMS_WEBHOOK;
use pgb_domain::repo::{
    auto_card, cards, ir_gateway_payments, manual_auto_approve_rules, secrets, settings as settings_repo,
    transactions, wallets,
};
use pgb_services::payments::gateway_admin::{
    mask_secret, sms_webhook_url, tonpays_callback_url, tonpays_test_connection,
};
use pgb_services::payments::ir_gateways::Provider;
use pgb_services::payments::ir_gateways::panel::{self as gateways, ALL_PROVIDERS};
use pgb_services::payments::support::{py_int, py_str};
use pgb_services::payments::tonpays;
use serde_json::{Map, Value, json};

use crate::auth::panel::{self, PanelActor};
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::payments::{
    PanelAutoApproveRuleRow, PanelAutoCardResponse, PanelAutoCardSaveRequest, PanelAutoCardStats,
    PanelCardActionRequest, PanelCardCreateRequest, PanelCardRow, PanelIrGatewayRow,
    PanelIrGatewaySaveRequest, PanelIrGatewayStats, PanelIrGatewayTestRequest, PanelIrGatewaysResponse,
    PanelPaymentsResponse, PanelRuleCreateRequest, PanelRuleDeleteRequest, PanelRuleToggleRequest,
    PanelTonPaysResponse, PanelTonPaysSaveRequest, PanelTonPaysStats, PanelTonPaysTestRequest,
    PanelWalletCreateRequest, PanelWalletDeleteRequest, PanelWalletRow, WALLET_TYPES,
};
use crate::panel_ops::finance;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/panel/payments", payments_overview)
        .post("/panel/payments/wallets/create", wallet_create)
        .post("/panel/payments/wallets/delete", wallet_delete)
        .post("/panel/payments/cards/create", card_create)
        .post("/panel/payments/cards/activate", card_activate)
        .post("/panel/payments/cards/delete", card_delete)
        .post("/panel/payments/rules/create", rule_create)
        .post("/panel/payments/rules/toggle", rule_toggle)
        .post("/panel/payments/rules/delete", rule_delete)
        .post("/panel/payments/ir-gateways", ir_gateways_overview)
        .post("/panel/payments/ir-gateways/save", ir_gateway_save)
        .post("/panel/payments/ir-gateways/test", ir_gateway_test)
        .post("/panel/payments/auto-card", auto_card_overview)
        .post("/panel/payments/auto-card/save", auto_card_save)
        .post("/panel/payments/auto-card/rotate-key", auto_card_rotate_key)
        .post("/panel/payments/tonpays", tonpays_overview)
        .post("/panel/payments/tonpays/save", tonpays_save)
        .post("/panel/payments/tonpays/test", tonpays_test)
}

fn failed(error: &str) -> ActionResponse {
    ActionResponse::failure(error)
}

fn done(message: impl Into<String>) -> ActionResponse {
    ActionResponse {
        message: Some(message.into()),
        ..ActionResponse::default()
    }
}

fn outcome(ok: bool, message: String) -> ActionResponse {
    ActionResponse {
        ok,
        error: (!ok).then(|| message.clone()),
        message: ok.then_some(message),
    }
}

fn with_elapsed(ok: bool, message: String, started: Instant) -> String {
    if ok {
        format!("{message} ({}ms)", started.elapsed().as_millis())
    } else {
        message
    }
}

async fn log(
    state: &ApiState,
    actor: &PanelActor,
    action: &str,
    target_type: &str,
    target_id: Option<String>,
    detail: Option<Value>,
) {
    finance::audit(&state.app.db, actor, action, Some(target_type), target_id, detail).await;
}

fn card_digits(number: &str) -> String {
    number.chars().filter(|ch| ch.is_numeric()).collect()
}

fn last_chars(text: &str, count: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars[chars.len().saturating_sub(count)..].iter().collect()
}

fn int_or_zero(value: Option<&Value>) -> anyhow::Result<i64> {
    match value {
        Some(value) if json_truthy(value) => {
            py_int(value).ok_or_else(|| anyhow::anyhow!("invalid integer setting: {value}"))
        }
        _ => Ok(0),
    }
}

async fn payments_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelPaymentsResponse>> {
    let db = &state.app.db;
    panel::run(&state, &caller, &payload, |_| async move {
        let (wallet_rows, card_rows, rule_rows) = tokio::join!(
            wallets::get_all_wallets(db),
            cards::get_all_cards(db),
            manual_auto_approve_rules::get_all(db, false),
        );
        let (card_rows, rule_rows) = (card_rows?, rule_rows?);
        let taken: Vec<String> = wallet_rows
            .iter()
            .map(|wallet| wallet.r#type.to_uppercase())
            .collect();
        Ok(PanelPaymentsResponse {
            wallets: wallet_rows
                .iter()
                .map(|wallet| PanelWalletRow {
                    id: wallet.id,
                    kind: wallet.r#type.clone(),
                    address: wallet.address.clone(),
                    has_api_key: wallet.api_key.as_deref().is_some_and(|key| !key.is_empty()),
                })
                .collect(),
            available_wallet_types: WALLET_TYPES
                .iter()
                .filter(|value| !taken.iter().any(|kind| kind == *value))
                .map(|value| (*value).to_string())
                .collect(),
            cards: card_rows
                .into_iter()
                .map(|card| PanelCardRow {
                    id: card.id,
                    number: card.number,
                    name: card.name,
                    active: card.active.unwrap_or(false),
                })
                .collect(),
            rules: rule_rows
                .into_iter()
                .map(|rule| PanelAutoApproveRuleRow {
                    id: rule.id,
                    min_successful_tx: rule.min_successful_tx,
                    max_successful_tx: rule.max_successful_tx,
                    auto_approve_delay_minutes: rule.auto_approve_delay_minutes,
                    is_active: rule.is_active,
                })
                .collect(),
            ..PanelPaymentsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn wallet_create(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelWalletCreateRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let wallet_type = request.wallet_type.trim().to_uppercase();
        if !WALLET_TYPES.contains(&wallet_type.as_str()) {
            return Ok(failed(fa("api_payments.bad_coin")));
        }
        let api_key = request.api_key.trim();
        let created = wallets::create_wallet(
            &state_ref.app.db,
            request.address.trim(),
            &wallet_type,
            (!api_key.is_empty()).then_some(api_key),
        )
        .await;
        if created.is_none() {
            return Ok(failed(fa("api_payments.wallet_exists")));
        }
        log(
            state_ref,
            &actor,
            "wallet_create",
            "wallet",
            Some(wallet_type),
            None,
        )
        .await;
        Ok(done(fa("api_payments.wallet_added")))
    })
    .await
    .map(Json)
}

async fn wallet_delete(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelWalletDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let wallet_id = payload.wallet_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let ok = wallets::delete_wallet(&state_ref.app.db, wallet_id).await;
        log(
            state_ref,
            &actor,
            "wallet_delete",
            "wallet",
            Some(wallet_id.to_string()),
            None,
        )
        .await;
        if !ok {
            return Ok(failed(fa("api_payments.wallet_not_found")));
        }
        Ok(done(fa("api_payments.wallet_deleted")))
    })
    .await
    .map(Json)
}

async fn card_create(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCardCreateRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let number = card_digits(&request.number);
        if number.chars().count() < 12 {
            return Ok(failed(fa("api_payments.bad_card_number")));
        }
        let card = cards::add_card(&state_ref.app.db, &number, request.name.trim(), request.active).await;
        if card.is_none() {
            return Ok(failed(fa("api_payments.card_not_saved")));
        }
        log(
            state_ref,
            &actor,
            "card_create",
            "manual_card",
            Some(last_chars(&number, 4)),
            None,
        )
        .await;
        Ok(done(fa("api_payments.card_added")))
    })
    .await
    .map(Json)
}

async fn card_activate(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCardActionRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let card_id = payload.card_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let card = cards::set_active(&state_ref.app.db, card_id).await?;
        log(
            state_ref,
            &actor,
            "card_activate",
            "manual_card",
            Some(card_id.to_string()),
            None,
        )
        .await;
        if card.is_none() {
            return Ok(failed(fa("api_payments.card_not_found")));
        }
        Ok(done(fa("api_payments.card_activated")))
    })
    .await
    .map(Json)
}

async fn card_delete(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelCardActionRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let card_id = payload.card_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let ok = cards::delete_card(&state_ref.app.db, card_id).await?;
        log(
            state_ref,
            &actor,
            "card_delete",
            "manual_card",
            Some(card_id.to_string()),
            None,
        )
        .await;
        if !ok {
            return Ok(failed(fa("api_payments.card_not_found")));
        }
        Ok(done(fa("api_payments.card_deleted")))
    })
    .await
    .map(Json)
}

async fn rule_create(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRuleCreateRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let maximum = request.max_successful_tx;
        if maximum.is_some_and(|max| max < request.min_successful_tx) {
            return Ok(failed(fa("api_payments.rule_range")));
        }
        manual_auto_approve_rules::create(
            &state_ref.app.db,
            request.min_successful_tx,
            maximum,
            request.auto_approve_delay_minutes,
            true,
            None,
        )
        .await?;
        log(
            state_ref,
            &actor,
            "auto_approve_rule_create",
            "auto_approve_rule",
            None,
            Some(json!({
                "min": request.min_successful_tx,
                "max": maximum,
                "delay": request.auto_approve_delay_minutes,
            })),
        )
        .await;
        Ok(done(fa("api_payments.rule_added")))
    })
    .await
    .map(Json)
}

async fn rule_toggle(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRuleToggleRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let (rule_id, is_active) = (payload.rule_id, payload.is_active);
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let updated = manual_auto_approve_rules::update(
            &state_ref.app.db,
            rule_id,
            vec![("is_active", SqlValue::from(is_active))],
        )
        .await?;
        log(
            state_ref,
            &actor,
            "auto_approve_rule_update",
            "auto_approve_rule",
            Some(rule_id.to_string()),
            None,
        )
        .await;
        if updated.is_none() {
            return Ok(failed(fa("api_payments.rule_not_found")));
        }
        Ok(done(fa("api_payments.rule_toggled")))
    })
    .await
    .map(Json)
}

async fn rule_delete(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRuleDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let rule_id = payload.rule_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let ok = manual_auto_approve_rules::delete(&state_ref.app.db, rule_id).await?;
        log(
            state_ref,
            &actor,
            "auto_approve_rule_delete",
            "auto_approve_rule",
            Some(rule_id.to_string()),
            None,
        )
        .await;
        if !ok {
            return Ok(failed(fa("api_payments.rule_not_found")));
        }
        Ok(done(fa("api_payments.rule_deleted")))
    })
    .await
    .map(Json)
}

async fn ir_gateways_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelIrGatewaysResponse>> {
    let db = &state.app.db;
    let webapp_url = state.app.config.webapp_url.clone();
    panel::run(&state, &caller, &payload, |_| async move {
        let Some(settings) = settings_repo::get_settings(db).await else {
            return Ok(PanelIrGatewaysResponse::failure(fa("api_payments.no_settings")));
        };
        let since = tehran_day_start(chrono::Utc::now());
        let stats = ir_gateway_payments::ir_gateway_stats_since(db, since).await?;
        let mut rows = Vec::new();
        for provider in ALL_PROVIDERS {
            let key = provider.key();
            let values = gateways::gateway_values(&settings, key);
            let merchant = gateways::stored_merchant(&settings, key);
            let flag = |name: &str| values.get(name).is_some_and(json_truthy);
            let stat = stats
                .iter()
                .find(|(gateway, _)| gateway == key)
                .map(|(_, stat)| PanelIrGatewayStats {
                    paid_today: stat.paid_today,
                    amount_today: stat.amount_today,
                    open_payments: stat.open_payments,
                    failed_today: stat.failed_today,
                })
                .unwrap_or_default();
            rows.push(PanelIrGatewayRow {
                key: key.to_string(),
                title: provider.title().to_string(),
                enabled: flag("enabled"),
                sandbox: flag("sandbox"),
                ready: gateways::is_ready(&settings, &webapp_url, key),
                has_merchant: !merchant.is_empty(),
                merchant_masked: gateways::mask_merchant(&merchant),
                merchant_pattern: gateways::merchant_pattern(provider).to_string(),
                merchant_hint: gateways::merchant_hint(provider).to_string(),
                sandbox_hint: gateways::sandbox_hint(provider).to_string(),
                deposit_min: int_or_zero(values.get("deposit_min"))?,
                deposit_max: int_or_zero(values.get("deposit_max"))?,
                bonus_enabled: flag("bonus_enabled"),
                bonus_percent: int_or_zero(values.get("bonus_percent"))?,
                callback_url: gateways::callback_url(&webapp_url, key),
                stats: stat,
            });
        }
        Ok(PanelIrGatewaysResponse {
            gateways: rows,
            ..PanelIrGatewaysResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn ir_gateway_save(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelIrGatewaySaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let db = &state_ref.app.db;
        let Some(provider) = Provider::from_key(&request.gateway) else {
            return Ok(failed(fa("api_payments.bad_gateway")));
        };
        let Some(settings) = settings_repo::get_settings(db).await else {
            return Ok(failed(fa("api_payments.no_settings")));
        };
        let key = provider.key();
        let current = gateways::gateway_values(&settings, key);
        let mut changes = Map::new();
        if let Some(enabled) = request.enabled {
            changes.insert("enabled".into(), enabled.into());
        }
        let mut merchant = gateways::stored_merchant(&settings, key);
        if request.clear_merchant {
            merchant = String::new();
            changes.insert("merchant".into(), "".into());
        } else if !request.merchant_id.trim().is_empty() {
            merchant = request.merchant_id.trim().to_string();
            if !gateways::is_valid_merchant(provider, &merchant) {
                return Ok(failed(&fa_with(
                    "api_payments.bad_merchant",
                    &[("error", &gateways::merchant_hint(provider))],
                )));
            }
            changes.insert("merchant".into(), merchant.clone().into());
        }
        let sandbox = request
            .sandbox
            .unwrap_or_else(|| current.get("sandbox").is_some_and(json_truthy));
        if !sandbox && !gateways::is_valid_merchant(provider, &merchant) {
            return Ok(failed(&fa_with(
                "api_payments.merchant_needed_for_live",
                &[("gateway", &provider.title())],
            )));
        }
        changes.insert("sandbox".into(), sandbox.into());
        let new_min = match request.deposit_min {
            Some(value) => value,
            None => int_or_zero(current.get("deposit_min"))?,
        };
        let new_max = match request.deposit_max {
            Some(value) => value,
            None => int_or_zero(current.get("deposit_max"))?,
        };
        if new_max < new_min {
            return Ok(failed(fa("api_payments.deposit_range")));
        }
        changes.insert("deposit_min".into(), new_min.into());
        changes.insert("deposit_max".into(), new_max.into());
        if let Some(enabled) = request.bonus_enabled {
            changes.insert("bonus_enabled".into(), enabled.into());
        }
        if let Some(percent) = request.bonus_percent {
            changes.insert("bonus_percent".into(), percent.into());
        }
        let stored = gateways::updated_settings(&settings, key, &changes);
        settings_repo::update_setting(db, settings.id, &[("ir_gateways", stored)]).await;
        let detail: Map<String, Value> = changes
            .into_iter()
            .filter(|(name, _)| name != "merchant")
            .collect();
        log(
            state_ref,
            &actor,
            "ir_gateway_settings_update",
            "settings",
            Some(key.to_string()),
            Some(Value::Object(detail)),
        )
        .await;
        Ok(done(fa_with(
            "api_payments.gateway_saved",
            &[("gateway", &provider.title())],
        )))
    })
    .await
    .map(Json)
}

async fn ir_gateway_test(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelIrGatewayTestRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let db = &state.app.db;
    let webapp_url = state.app.config.webapp_url.clone();
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |_| async move {
        let Some(provider) = Provider::from_key(&request.gateway) else {
            return Ok(failed(fa("api_payments.bad_gateway")));
        };
        let mut merchant = request.merchant_id.trim().to_string();
        if !merchant.is_empty() && !gateways::is_valid_merchant(provider, &merchant) {
            return Ok(failed(&fa_with(
                "api_payments.bad_merchant",
                &[("error", &gateways::merchant_hint(provider))],
            )));
        }
        if merchant.is_empty() {
            merchant = settings_repo::get_settings(db)
                .await
                .map(|settings| gateways::stored_merchant(&settings, provider.key()))
                .unwrap_or_default();
        }
        if !request.sandbox && merchant.is_empty() {
            return Ok(failed(&fa_with(
                "api_payments.merchant_missing",
                &[("gateway", &provider.title())],
            )));
        }
        let started = Instant::now();
        let (ok, message) =
            gateways::test_connection(&webapp_url, provider, &merchant, request.sandbox).await;
        Ok(outcome(ok, with_elapsed(ok, message, started)))
    })
    .await
    .map(Json)
}

fn text_setting(settings: &Settings, key: &str) -> String {
    settings
        .get(key)
        .filter(json_truthy)
        .map(|value| py_str(&value))
        .unwrap_or_default()
}

async fn auto_card_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelAutoCardResponse>> {
    let db = &state.app.db;
    let webapp_url = state.app.config.webapp_url.clone();
    panel::run(&state, &caller, &payload, |_| async move {
        let Some(settings) = settings_repo::get_settings(db).await else {
            return Ok(PanelAutoCardResponse::failure(fa("api_payments.no_settings")));
        };
        let since = tehran_day_start(chrono::Utc::now());
        let (pending, breakdown) = tokio::try_join!(
            auto_card::count_pending(db),
            transactions::get_breakdown(db, since, None),
        )?;
        let value = |name: &str| {
            breakdown
                .iter()
                .find(|(key, _)| key == name)
                .map_or(0, |(_, value)| *value)
        };
        let visibility = match text_setting(&settings, "auto_card_visibility").as_str() {
            "all" => "all",
            _ => "safe_mode",
        };
        Ok(PanelAutoCardResponse {
            enabled: settings.flag("auto_cart"),
            visibility: visibility.to_string(),
            card_number: text_setting(&settings, "cart_num"),
            card_name: text_setting(&settings, "cart_name"),
            deposit_min: settings.get_i64("auto_deposit_min").unwrap_or(0),
            deposit_max: settings.get_i64("auto_deposit_max").unwrap_or(0),
            bonus_enabled: settings.flag("auto_bonus_enabled"),
            bonus_percent: settings.get_i64("auto_bonus_percent").unwrap_or(0),
            webhook_url: sms_webhook_url(&webapp_url),
            api_key: secrets::get_sms_webhook_secret(),
            stats: PanelAutoCardStats {
                pending_invoices: pending,
                approved_today: value("auto_approved_count"),
                amount_today: value("auto_approved_sum"),
            },
            ..PanelAutoCardResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn auto_card_save(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelAutoCardSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let db = &state_ref.app.db;
        let Some(settings) = settings_repo::get_settings(db).await else {
            return Ok(failed(fa("api_payments.no_settings")));
        };
        let stored = |key: &str| settings.get_i64(key).unwrap_or(0);
        let new_min = request.deposit_min.unwrap_or_else(|| stored("auto_deposit_min"));
        let new_max = request.deposit_max.unwrap_or_else(|| stored("auto_deposit_max"));
        if new_max < new_min {
            return Ok(failed(fa("api_payments.deposit_range")));
        }
        let mut updates: Vec<(&str, Value)> = vec![
            ("auto_deposit_min", new_min.into()),
            ("auto_deposit_max", new_max.into()),
        ];
        if let Some(enabled) = request.enabled {
            updates.push(("auto_cart", enabled.into()));
        }
        if let Some(visibility) = &request.visibility {
            updates.push(("auto_card_visibility", visibility.clone().into()));
        }
        for (key, value) in [
            ("cart_num", &request.card_number),
            ("cart_name", &request.card_name),
        ] {
            if let Some(value) = value.as_deref().map(str::trim) {
                updates.push((key, (!value.is_empty()).then_some(value).into()));
            }
        }
        if let Some(enabled) = request.bonus_enabled {
            updates.push(("auto_bonus_enabled", enabled.into()));
        }
        if let Some(percent) = request.bonus_percent {
            updates.push(("auto_bonus_percent", percent.into()));
        }
        settings_repo::update_setting(db, settings.id, &updates).await;
        let detail: Map<String, Value> = updates
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect();
        log(
            state_ref,
            &actor,
            "auto_card_settings_update",
            "settings",
            Some("auto_card".to_string()),
            Some(Value::Object(detail)),
        )
        .await;
        Ok(done(fa("api_payments.auto_card_saved")))
    })
    .await
    .map(Json)
}

async fn auto_card_rotate_key(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    panel::run(&state, &caller, &payload, |actor| async move {
        secrets::rotate(&state_ref.app.db, SECRET_SMS_WEBHOOK).await?;
        log(
            state_ref,
            &actor,
            "sms_webhook_rotate",
            "secret",
            Some(SECRET_SMS_WEBHOOK.to_string()),
            None,
        )
        .await;
        Ok(done(fa("api_payments.sms_key_rotated")))
    })
    .await
    .map(Json)
}

async fn tonpays_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelTonPaysResponse>> {
    let db = &state.app.db;
    let webapp_url = state.app.config.webapp_url.clone();
    panel::run(&state, &caller, &payload, |_| async move {
        let Some(settings) = settings_repo::get_settings(db).await else {
            return Ok(PanelTonPaysResponse::failure(fa("api_payments.no_settings")));
        };
        let api_key = tonpays::api_key_for(&settings, "standard");
        let custom_key = tonpays::api_key_for(&settings, "custom");
        let (deposit_min, deposit_max) = tonpays::deposit_limits(&settings);
        let stats = finance::tonpays_stats(db, tehran_day_start(chrono::Utc::now())).await?;
        Ok(PanelTonPaysResponse {
            enabled: settings.flag("tonpays_enabled"),
            mode: tonpays::gateway_mode(&settings).to_string(),
            api_key_masked: mask_secret(Some(&api_key)),
            custom_key_masked: mask_secret(Some(&custom_key)),
            has_api_key: !api_key.is_empty(),
            has_custom_key: !custom_key.is_empty(),
            ready: tonpays::is_ready(&settings),
            deposit_min,
            deposit_max,
            bonus_enabled: settings.flag("tonpays_bonus_enabled"),
            bonus_percent: settings.get_i64("tonpays_bonus_percent").unwrap_or(0),
            webhook_url: tonpays_callback_url(&webapp_url),
            stats: PanelTonPaysStats {
                paid_today: stats.paid,
                amount_today: stats.amount,
                open_invoices: stats.open,
                failed_today: stats.failed,
            },
            ..PanelTonPaysResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn tonpays_save(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTonPaysSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state_ref = &state;
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let db = &state_ref.app.db;
        let Some(settings) = settings_repo::get_settings(db).await else {
            return Ok(failed(fa("api_payments.no_settings")));
        };
        let mut updates: Vec<(&str, Value)> = Vec::new();
        if let Some(enabled) = request.enabled {
            updates.push(("tonpays_enabled", enabled.into()));
        }
        if let Some(mode) = &request.mode {
            updates.push(("tonpays_mode", mode.clone().into()));
        }
        for (name, clear, value) in [
            ("tonpays_api_key", request.clear_api_key, &request.api_key),
            (
                "tonpays_custom_key",
                request.clear_custom_key,
                &request.custom_key,
            ),
        ] {
            let value = value.trim();
            if clear {
                updates.push((name, "".into()));
            } else if !value.is_empty() {
                updates.push((name, value.into()));
            }
        }
        let (current_min, current_max) = tonpays::deposit_limits(&settings);
        let new_min = request.deposit_min.unwrap_or(current_min);
        let new_max = request.deposit_max.unwrap_or(current_max);
        if new_max < new_min {
            return Ok(failed(fa("api_payments.deposit_range")));
        }
        updates.push(("tonpays_deposit_min", new_min.into()));
        updates.push(("tonpays_deposit_max", new_max.into()));
        if let Some(enabled) = request.bonus_enabled {
            updates.push(("tonpays_bonus_enabled", enabled.into()));
        }
        if let Some(percent) = request.bonus_percent {
            updates.push(("tonpays_bonus_percent", percent.into()));
        }
        settings_repo::update_setting(db, settings.id, &updates).await;
        let detail: Map<String, Value> = updates
            .into_iter()
            .filter(|(key, _)| !key.ends_with("_key"))
            .map(|(key, value)| (key.to_string(), value))
            .collect();
        log(
            state_ref,
            &actor,
            "tonpays_settings_update",
            "settings",
            Some("tonpays".to_string()),
            Some(Value::Object(detail)),
        )
        .await;
        Ok(done(fa("api_payments.tonpays_saved")))
    })
    .await
    .map(Json)
}

async fn tonpays_test(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTonPaysTestRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let db = &state.app.db;
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |_| async move {
        let mut key = request.api_key.trim().to_string();
        if key.is_empty() {
            key = settings_repo::get_settings(db)
                .await
                .map(|settings| tonpays::api_key_for(&settings, &request.mode))
                .unwrap_or_default();
        }
        if key.is_empty() {
            return Ok(failed(fa("api_payments.tonpays_key_missing")));
        }
        let started = Instant::now();
        let (ok, message) = tonpays_test_connection(&key, &request.mode).await;
        Ok(outcome(ok, with_elapsed(ok, message, started)))
    })
    .await
    .map(Json)
}
