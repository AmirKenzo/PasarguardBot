use axum::extract::State;
use pgb_core::i18n::{fa, fa_with};
use pgb_domain::db::json_truthy;
use pgb_domain::models::Settings;
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo;
use pgb_domain::settings::default_settings_sections;
use pgb_services::payments::support::{parse_py_float, py_str};
use serde_json::{Value, json};

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::settings::{
    PanelSelectOption, PanelSettingField, PanelSettingSection, PanelSettingsResponse,
    PanelSettingsSaveRequest,
};
use crate::panel_ops::finance::audit;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/panel/settings", read_settings)
        .post("/panel/settings/save", save_settings)
}

// Telegram only accepts these as a message reaction.
const START_REACTION_EMOJIS: &[&str] = &[
    "👍",
    "👎",
    "❤",
    "🔥",
    "🥰",
    "👏",
    "😁",
    "🤔",
    "🤯",
    "😱",
    "🤬",
    "😢",
    "🎉",
    "🤩",
    "🤮",
    "💩",
    "🙏",
    "👌",
    "🕊",
    "🤡",
    "🥱",
    "🥴",
    "😍",
    "🐳",
    "❤🔥",
    "🌚",
    "🌭",
    "💯",
    "🤣",
    "⚡",
    "🍌",
    "🏆",
    "💔",
    "🤨",
    "😐",
    "🍓",
    "🍾",
    "💋",
    "🖕",
    "😈",
    "😴",
    "😭",
    "🤓",
    "👻",
    "👨\u{200d}💻",
    "👀",
    "🎃",
    "🙈",
    "😇",
    "😨",
    "🤝",
    "✍",
    "🤗",
    "🫡",
    "🎅",
    "🎄",
    "☃",
    "💅",
    "🤪",
    "🗿",
    "🆒",
    "💘",
    "🙉",
    "🦄",
    "😘",
    "💊",
    "🙊",
    "😎",
    "👾",
    "🤷\u{200d}♂",
    "🤷",
    "🤷\u{200d}♀",
    "😡",
];

const START_MESSAGE_EFFECTS: [(&str, &str); 6] = [
    ("5104841245755180586", "🔥"),
    ("5107584321108051014", "👍"),
    ("5104858069142078462", "👎"),
    ("5159385139981059251", "❤\u{fe0f}"),
    ("5046509860389126442", "🎉"),
    ("5046589136895476101", "💩"),
];

const READONLY_FIELDS: [&str; 3] = ["arz_usd", "arz_trx", "arz_ton"];

const HIDDEN_FIELDS: [&str; 14] = [
    "pwa_app_name",
    "pwa_short_name",
    "pwa_description",
    "pwa_icon_updated_at",
    "miniapp_only_mode",
    "tonpays_enabled",
    "tonpays_mode",
    "tonpays_api_key",
    "tonpays_custom_key",
    "tonpays_deposit_min",
    "tonpays_deposit_max",
    "tonpays_bonus_enabled",
    "tonpays_bonus_percent",
    "ir_gateways",
];

const HIDDEN_SECTIONS: [&str; 1] = ["reseller_settings"];

const TEXT_FIELD_KEYS: [&str; 2] = ["cart_num", "cart_name"];

fn hidden(key: &str) -> bool {
    HIDDEN_FIELDS.contains(&key)
}

fn select_options(key: &str) -> Option<Vec<(String, String)>> {
    let pairs = |items: &[(&str, &str)]| {
        items
            .iter()
            .map(|(value, label)| ((*value).to_string(), (*label).to_string()))
            .collect::<Vec<_>>()
    };
    Some(match key {
        "start_reaction_emoji" => {
            let mut options = vec![(String::new(), fa("common.off").to_string())];
            options.extend(
                START_REACTION_EMOJIS
                    .iter()
                    .map(|emoji| ((*emoji).to_string(), (*emoji).to_string())),
            );
            options
        }
        "start_effect_id" => {
            let mut options = vec![("0".to_string(), fa("common.off").to_string())];
            options.extend(
                START_MESSAGE_EFFECTS
                    .iter()
                    .map(|(id, emoji)| ((*id).to_string(), (*emoji).to_string())),
            );
            options
        }
        "manual_card_visibility" => pairs(&[
            ("all", fa("api_settings.all_users")),
            ("safe_mode", fa("api_settings.safe_mode_only")),
        ]),
        "auto_card_visibility" => pairs(&[
            ("safe_mode", fa("api_settings.safe_mode_only")),
            ("all", fa("api_settings.all_users")),
        ]),
        "api_key_login_mode" => pairs(&[
            ("none", fa("api_settings.disabled")),
            ("phone_verified", fa("api_settings.phone_verified_only")),
            ("all", fa("api_settings.all_users")),
        ]),
        "miniapp_mode" => pairs(&[
            ("off", fa("common.off")),
            ("button", fa("api_settings.miniapp_button")),
            ("only", fa("api_settings.miniapp_only")),
        ]),
        _ => return None,
    })
}

fn current(setting: Option<&Settings>, section: &str, key: &str, default: &Value) -> Value {
    setting
        .and_then(|setting| setting.section(section))
        .and_then(Value::as_object)
        .and_then(|data| data.get(key))
        .cloned()
        .unwrap_or_else(|| default.clone())
}

fn stored_miniapp_mode(setting: Option<&Settings>) -> String {
    let Some(setting) = setting else {
        return "off".into();
    };
    let mut mode = setting
        .get("miniapp_mode")
        .filter(json_truthy)
        .map_or_else(|| "off".to_string(), |value| py_str(&value));
    if !["off", "button", "only"].contains(&mode.as_str()) {
        mode = "off".into();
    }
    if mode == "off" && setting.get("miniapp_only_mode").is_some_and(|v| json_truthy(&v)) {
        return "only".into();
    }
    mode
}

fn field_type(key: &str, default: &Value) -> &'static str {
    if select_options(key).is_some() {
        return "select";
    }
    match default {
        Value::Bool(_) => "bool",
        _ if TEXT_FIELD_KEYS.contains(&key) => "text",
        Value::String(_) => "text",
        _ => "number",
    }
}

fn build_field(setting: Option<&Settings>, section: &str, key: &str, default: &Value) -> PanelSettingField {
    let mut value = if key == "miniapp_mode" {
        Value::String(stored_miniapp_mode(setting))
    } else {
        current(setting, section, key, default)
    };
    let options = select_options(key).map(|options| {
        let text_value = match &value {
            Value::Null => String::new(),
            other => py_str(other),
        };
        value = if options.iter().any(|(item, _)| *item == text_value) {
            Value::String(text_value)
        } else {
            Value::String(options[0].0.clone())
        };
        options
            .into_iter()
            .map(|(value, label)| PanelSelectOption { value, label })
            .collect()
    });
    PanelSettingField {
        key: key.to_string(),
        kind: field_type(key, default).to_string(),
        default: default.clone(),
        value,
        options,
        read_only: READONLY_FIELDS.contains(&key),
    }
}

fn put(updates: &mut Vec<(String, Value)>, key: &str, value: Value) {
    match updates.iter_mut().find(|(name, _)| name == key) {
        Some(slot) => slot.1 = value,
        None => updates.push((key.to_string(), value)),
    }
}

fn coerce(raw: &Value, default: &Value) -> Option<Value> {
    match default {
        Value::Bool(_) => return Some(Value::Bool(json_truthy(raw))),
        Value::String(_) => {
            return Some(Value::String(match raw {
                Value::Null => String::new(),
                other => py_strip(&py_str(other)).to_string(),
            }));
        }
        _ => {}
    }
    let blank = match raw {
        Value::Null => true,
        Value::String(text) => py_strip(text).is_empty(),
        _ => false,
    };
    if blank {
        return Some(default.clone());
    }
    let text = py_str(raw).replace(',', "");
    let number = parse_py_float(py_strip(&text))?;
    if number.is_finite() && number.fract() == 0.0 && number.abs() < 9.2e18 {
        Some(json!(number as i64))
    } else {
        Some(json!(number))
    }
}

async fn read_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelSettingsResponse>> {
    let db = &state.app.db;
    panel::run(&state, &caller, &payload, |_| async move {
        let setting = repo::settings::get_settings(db).await;
        let setting = setting.as_deref();
        let defaults = default_settings_sections();
        Ok(PanelSettingsResponse {
            initialized: setting.is_some(),
            sections: defaults
                .into_iter()
                .filter(|(section, _)| !HIDDEN_SECTIONS.contains(section))
                .map(|(section, defaults)| PanelSettingSection {
                    key: section.to_string(),
                    fields: defaults
                        .iter()
                        .filter(|(key, _)| !hidden(key))
                        .map(|(key, default)| build_field(setting, section, key, default))
                        .collect(),
                })
                .collect(),
            ..PanelSettingsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn save_settings(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelSettingsSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let db = &state.app.db;
    let values = &payload.values;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let setting = repo::settings::get_settings(db).await;
        let mut updates: Vec<(String, Value)> = Vec::new();
        for (_, defaults) in default_settings_sections() {
            for (key, default) in &defaults {
                let Some(raw) = values.get(key) else {
                    continue;
                };
                if READONLY_FIELDS.contains(&key.as_str()) || hidden(key) {
                    continue;
                }
                if default.is_boolean() {
                    put(&mut updates, key, Value::Bool(json_truthy(raw)));
                    continue;
                }
                if let Some(options) = select_options(key) {
                    let Some(text) = raw
                        .as_str()
                        .filter(|text| options.iter().any(|(item, _)| item == text))
                    else {
                        return Ok(ActionResponse::failure(fa_with(
                            "api_settings.bad_value",
                            &[("key", &key)],
                        )));
                    };
                    let value = if key == "start_effect_id" {
                        match text.parse::<i64>() {
                            Ok(number) => json!(number),
                            Err(_) => Value::String(text.to_string()),
                        }
                    } else {
                        Value::String(text.to_string())
                    };
                    put(&mut updates, key, value);
                    continue;
                }
                if TEXT_FIELD_KEYS.contains(&key.as_str()) {
                    let value = match raw {
                        Value::Null => Value::Null,
                        other => {
                            let text = py_strip(&py_str(other)).to_string();
                            if text.is_empty() {
                                Value::Null
                            } else {
                                Value::String(text)
                            }
                        }
                    };
                    put(&mut updates, key, value);
                    continue;
                }
                match coerce(raw, default) {
                    Some(value) => put(&mut updates, key, value),
                    None => {
                        return Ok(ActionResponse::failure(fa_with(
                            "api_settings.not_a_number",
                            &[("key", &key)],
                        )));
                    }
                }
            }
        }
        let only_mode = updates
            .iter()
            .find(|(key, _)| key == "miniapp_mode")
            .map(|(_, mode)| mode.as_str() == Some("only"));
        if let Some(only) = only_mode {
            put(&mut updates, "miniapp_only_mode", Value::Bool(only));
        }
        let pairs: Vec<(&str, Value)> = updates
            .iter()
            .map(|(key, value)| (key.as_str(), value.clone()))
            .collect();
        match setting {
            None => {
                repo::settings::add_setting(db, &pairs).await;
            }
            Some(setting) => {
                repo::settings::update_setting(db, setting.id, &pairs).await;
            }
        }
        let mut keys: Vec<&str> = updates.iter().map(|(key, _)| key.as_str()).collect();
        keys.sort_unstable();
        audit(
            db,
            &actor,
            "settings_update",
            Some("settings"),
            None,
            Some(json!({ "keys": keys })),
        )
        .await;
        Ok(ActionResponse {
            message: Some(fa("api_settings.saved").into()),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}
