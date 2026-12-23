use pgb_core::i18n::fa;
use std::collections::{BTreeMap, HashSet};

use axum::extract::State;
use pgb_core::i18n::{DEFAULT_LANGUAGE, language_code};
use pgb_domain::models::BotText;
use pgb_domain::pyfmt::{py_slice, py_strip};
use pgb_domain::repo::bot_texts;
use pgb_services::theme::catalog::{TextDefinition, default_text, text_keys_config, text_sections};
use serde_json::json;

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::ActionResponse;
use crate::models::panel::texts::{
    BANNER_POSITIONS, PanelTextDeleteRequest, PanelTextEntry, PanelTextSaveRequest, PanelTextSection,
    PanelTextsRequest, PanelTextsResponse,
};
use crate::panel_ops::content::audit;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

const UNLISTED_SECTION: &str = "unlisted";

pub fn router() -> Router {
    Router::new()
        .post("/panel/texts", list_texts)
        .post("/panel/texts/save", save_text)
        .post("/panel/texts/delete", delete_text)
}

fn entry(
    state: &ApiState,
    key: &str,
    definition: Option<&TextDefinition>,
    row: Option<&BotText>,
    lang: Option<&str>,
) -> PanelTextEntry {
    let lang = row.map(|r| r.lang.as_str()).or(lang);
    PanelTextEntry {
        key: key.to_string(),
        title: Some(
            definition
                .and_then(|d| d.title.clone())
                .unwrap_or_else(|| key.to_string()),
        ),
        placeholders: definition.map(|d| d.placeholders.clone()).unwrap_or_default(),
        value: row.map(|r| r.value.clone()),
        default_value: default_text(&state.app.i18n, key, lang).map(str::to_string),
        lang: lang.map(str::to_string),
        banner_url: row.and_then(|r| r.banner_url.clone()),
        banner_position: row.and_then(|r| r.banner_position.clone()),
        stored: row.is_some(),
    }
}

fn matches(
    state: &ApiState,
    query: &str,
    key: &str,
    definition: Option<&TextDefinition>,
    row: Option<&BotText>,
    lang: Option<&str>,
) -> bool {
    if query.is_empty() {
        return true;
    }
    let lang = row.map(|r| r.lang.as_str()).or(lang);
    let value = row
        .map(|r| r.value.as_str())
        .filter(|v| !v.is_empty())
        .or_else(|| default_text(&state.app.i18n, key, lang))
        .unwrap_or("");
    let title = definition.and_then(|d| d.title.as_deref()).unwrap_or("");
    let haystack = [key, title, value].join(" ").to_lowercase();
    haystack.contains(query)
}

fn stored_by_key(rows: Vec<BotText>, lang: Option<&str>) -> BTreeMap<String, BotText> {
    let mut stored: BTreeMap<String, BotText> = BTreeMap::new();
    for row in rows {
        if lang.is_some_and(|lang| row.lang != lang) {
            continue;
        }
        if row.lang == DEFAULT_LANGUAGE || !stored.contains_key(&row.key) {
            stored.insert(row.key.clone(), row);
        }
    }
    stored
}

fn text_lang(raw: &str) -> Option<&str> {
    let lang = py_slice(py_strip(raw), 10);
    (!lang.is_empty()).then_some(lang)
}

async fn list_texts(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTextsRequest>,
) -> ApiResult<Json<PanelTextsResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |_| async {
        let lang = language_code(py_strip(&payload.lang));
        let stored = stored_by_key(bot_texts::get_all(&state.app.db).await, lang);
        let query = py_strip(&payload.q).to_lowercase();
        let mut known: HashSet<&str> = HashSet::new();
        let mut sections = Vec::new();
        for section in text_sections() {
            let mut entries = Vec::new();
            for definition in text_keys_config(&section.key) {
                let key = definition.key.as_str();
                known.insert(key);
                let row = stored.get(key);
                if matches(state, &query, key, Some(definition), row, lang) {
                    entries.push(entry(state, key, Some(definition), row, lang));
                }
            }
            if !entries.is_empty() {
                sections.push(PanelTextSection {
                    key: section.key.clone(),
                    name: section.name.clone(),
                    icon: section.icon.clone(),
                    entries,
                });
            }
        }
        let extra: Vec<PanelTextEntry> = stored
            .iter()
            .filter(|(key, row)| {
                !known.contains(key.as_str()) && matches(state, &query, key, None, Some(row), lang)
            })
            .map(|(key, row)| entry(state, key, None, Some(row), lang))
            .collect();
        if !extra.is_empty() {
            sections.push(PanelTextSection {
                key: UNLISTED_SECTION.to_string(),
                name: None,
                icon: None,
                entries: extra,
            });
        }
        Ok(PanelTextsResponse {
            sections,
            ..PanelTextsResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn save_text(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTextSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let key = py_slice(py_strip(&payload.key), 100).to_string();
        if key.is_empty() {
            return Ok(ActionResponse::failure(fa("api_texts.key_required")));
        }
        let position = if BANNER_POSITIONS.contains(&payload.banner_position.as_str()) {
            payload.banner_position.as_str()
        } else {
            ""
        };
        let banner_url = py_strip(&payload.banner_url);
        let ok = bot_texts::set_text(
            &state.app.db,
            &key,
            &payload.value,
            text_lang(&payload.lang),
            (!banner_url.is_empty()).then_some(banner_url),
            (!position.is_empty()).then_some(position),
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_texts.not_saved")));
        }
        audit(
            state,
            &actor,
            "bot_text_update",
            Some("bot_text"),
            Some(key),
            Some(json!({
                "length": payload.value.chars().count(),
                "banner": !banner_url.is_empty(),
            })),
        )
        .await;
        Ok(ActionResponse {
            message: Some(fa("api_texts.saved").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn delete_text(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTextDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let key = py_slice(py_strip(&payload.key), 100).to_string();
        if key.is_empty() {
            return Ok(ActionResponse::failure(fa("api_texts.key_required")));
        }
        let ok = bot_texts::delete_text(&state.app.db, &key, text_lang(&payload.lang)).await;
        audit(
            state,
            &actor,
            "bot_text_delete",
            Some("bot_text"),
            Some(key),
            None,
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_texts.not_customized")));
        }
        Ok(ActionResponse {
            message: Some(fa("api_texts.reset").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}
