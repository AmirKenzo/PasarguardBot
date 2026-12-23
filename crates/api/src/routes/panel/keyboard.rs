use pgb_core::i18n::fa;
use std::collections::{BTreeSet, HashMap, HashSet};

use axum::extract::State;
use pgb_core::i18n::DEFAULT_LANGUAGE;
use pgb_domain::models::KeyboardButton;
use pgb_domain::pyfmt::{py_slice, py_strip};
use pgb_domain::repo::keyboards::{self, ButtonUpdate};
use pgb_domain::repo::settings;
use pgb_domain::texts::{keyboard_button_default, keyboard_button_defaults};
use pgb_services::theme::catalog::{
    GLASS_STYLE, STYLE_OPTIONS, button_default_style, button_section, button_title, button_title_keys,
    current_home_layout, glass_text, home_button_keys, is_home_key, placement_of, section_slugs,
    unglass_text,
};
use pgb_services::theme::home_button_conditions;
use serde_json::json;

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::keyboard::{
    PanelKeyboardButton, PanelKeyboardButtonSaveRequest, PanelKeyboardIconClearRequest,
    PanelKeyboardLayoutRequest, PanelKeyboardResponse,
};
use crate::panel_ops::content::{audit, parse_icon};
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

const ENGLISH: &str = "en";

pub fn router() -> Router {
    Router::new()
        .post("/panel/keyboard", keyboard_overview)
        .post("/panel/keyboard/layout", save_layout)
        .post("/panel/keyboard/layout/reset", reset_layout)
        .post("/panel/keyboard/button", save_button)
        .post("/panel/keyboard/icon-clear", clear_icon)
}

fn done(message: &str) -> ActionResponse {
    ActionResponse {
        message: Some(message.to_string()),
        ..ActionResponse::default()
    }
}

async fn keyboard_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelKeyboardResponse>> {
    let state = &state;
    let response = panel::run(state, &caller, &payload, |_| async {
        let db = &state.app.db;
        let cache = keyboards::button_cache(db).await;
        let rows = cache.rows();
        let setting = settings::get_settings(db).await;
        let conditions = home_button_conditions(state).await?;
        let buttons: HashMap<&str, &KeyboardButton> =
            rows.iter().map(|row| (row.button_key.as_str(), row)).collect();
        let defaults = keyboard_button_defaults(&state.app.i18n, DEFAULT_LANGUAGE);
        let mut known_set: BTreeSet<String> = buttons.keys().map(|key| key.to_string()).collect();
        known_set.extend(button_title_keys().map(str::to_string));
        known_set.extend(defaults.keys().cloned());
        known_set.extend(home_button_keys().map(str::to_string));

        let entries = known_set
            .into_iter()
            .map(|key| {
                let key = key.as_str();
                let row = buttons.get(key).copied();
                let (default_style, default_icon) = button_default_style(key);
                PanelKeyboardButton {
                    key: key.to_string(),
                    section: button_section(key).to_string(),
                    title: Some(button_title(key).map_or_else(|| key.to_string(), str::to_string)),
                    default_text: Some(
                        defaults
                            .get(key)
                            .map(String::as_str)
                            .or_else(|| button_title(key))
                            .map_or_else(|| key.to_string(), str::to_string),
                    ),
                    text: row
                        .filter(|r| !r.button_text.is_empty())
                        .map(|r| unglass_text(&r.button_text)),
                    default_text_en: keyboard_button_default(&state.app.i18n, key, ENGLISH),
                    text_en: cache.label(key, ENGLISH).map(str::to_string),
                    style: row.and_then(|r| r.button_style.clone()),
                    default_style: default_style.map(str::to_string),
                    default_icon,
                    icon: row.and_then(|r| r.button_icon),
                    hidden: row.is_some_and(|r| r.hidden),
                    in_home: is_home_key(key),
                    blocked: conditions.get(key).cloned().unwrap_or_default(),
                }
            })
            .collect();

        Ok(PanelKeyboardResponse {
            layout: current_home_layout(&placement_of(rows.iter())),
            buttons: entries,
            home_keys: home_button_keys().map(str::to_string).collect(),
            sections: section_slugs(),
            premium_emoji_enabled: setting.as_deref().is_some_and(|s| s.flag("premium_emoji_status")),
            ..PanelKeyboardResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn save_layout(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelKeyboardLayoutRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let allowed: HashSet<&str> = home_button_keys().collect();
        let mut placement: Vec<(String, (i64, i64))> = Vec::new();
        let mut row_index = 0;
        for keys in &payload.layout {
            let row: Vec<&String> = keys
                .iter()
                .filter(|key| {
                    allowed.contains(key.as_str()) && !placement.iter().any(|(placed, _)| placed == *key)
                })
                .collect();
            if row.is_empty() {
                continue;
            }
            for (position, key) in row.into_iter().enumerate() {
                let spot = (row_index, position as i64);
                match placement.iter_mut().find(|(placed, _)| placed == key) {
                    Some(entry) => entry.1 = spot,
                    None => placement.push((key.clone(), spot)),
                }
            }
            row_index += 1;
        }
        if placement.is_empty() {
            return Ok(ActionResponse::failure(fa("api_keyboard.layout_empty")));
        }
        let hidden: HashSet<String> = payload
            .hidden
            .iter()
            .filter(|key| placement.iter().any(|(placed, _)| placed == *key))
            .cloned()
            .collect();
        let ok = keyboards::set_home_layout(&state.app.db, &placement, &hidden).await;
        let sorted_hidden: BTreeSet<&String> = hidden.iter().collect();
        audit(
            state,
            &actor,
            "keyboard_layout_update",
            Some("keyboard"),
            None,
            Some(json!({ "buttons": placement.len(), "hidden": sorted_hidden })),
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_common.layout_not_saved")));
        }
        Ok(done(fa("api_keyboard.layout_saved")))
    })
    .await?;
    Ok(Json(response))
}

async fn reset_layout(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, payload, |actor| async move {
        let ok = keyboards::reset_home_layout(&state.app.db).await;
        audit(
            state,
            &actor,
            "keyboard_layout_reset",
            Some("keyboard"),
            None,
            None,
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_keyboard.layout_not_reset")));
        }
        Ok(done(fa("api_keyboard.layout_reset")))
    })
    .await?;
    Ok(Json(response))
}

async fn save_button(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelKeyboardButtonSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let key = py_slice(py_strip(&payload.key), 100).to_string();
        if key.is_empty() {
            return Ok(ActionResponse::failure(fa("api_keyboard.button_key_required")));
        }
        let style = if STYLE_OPTIONS.contains(&payload.style.as_str()) {
            payload.style.as_str()
        } else {
            ""
        };
        // "none" clears the built-in default colour, "" leaves it in place.
        let style_value = match style {
            "" => None,
            "none" => Some(""),
            other => Some(other),
        };
        // The glassy look is baked into the stored text; presses match against that text.
        let mut label = unglass_text(py_strip(&payload.text));
        if style == GLASS_STYLE {
            label = glass_text(&label);
        }
        let icon_raw = py_strip(&payload.icon);
        let Ok(icon_value) = parse_icon(icon_raw) else {
            return Ok(ActionResponse::failure(fa("api_common.bad_emoji_id")));
        };
        let mut ok = keyboards::set_button(
            &state.app.db,
            &key,
            ButtonUpdate {
                button_text: Some(&label),
                button_style: style_value,
                button_icon: icon_value,
                clear_icon: icon_raw.is_empty(),
                ..ButtonUpdate::default()
            },
        )
        .await;
        if ok && let Some(text_en) = &payload.text_en {
            let label_en = unglass_text(py_strip(text_en));
            ok = keyboards::set_button_label(&state.app.db, &key, ENGLISH, &label_en).await;
        }
        audit(
            state,
            &actor,
            "keyboard_button_update",
            Some("keyboard_button"),
            Some(key),
            Some(json!({ "style": style_value, "icon": icon_value })),
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_common.button_not_saved")));
        }
        Ok(done(fa("api_common.button_saved")))
    })
    .await?;
    Ok(Json(response))
}

async fn clear_icon(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelKeyboardIconClearRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let key = py_slice(py_strip(&payload.key), 100).to_string();
        if key.is_empty() {
            return Ok(ActionResponse::failure(fa("api_keyboard.button_key_required")));
        }
        let ok = keyboards::set_button(
            &state.app.db,
            &key,
            ButtonUpdate {
                clear_icon: true,
                ..ButtonUpdate::default()
            },
        )
        .await;
        audit(
            state,
            &actor,
            "keyboard_icon_clear",
            Some("keyboard_button"),
            Some(key),
            None,
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_keyboard.icon_not_deleted")));
        }
        Ok(done(fa("api_keyboard.icon_deleted")))
    })
    .await?;
    Ok(Json(response))
}
