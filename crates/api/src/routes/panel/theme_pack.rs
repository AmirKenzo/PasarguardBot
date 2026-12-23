use pgb_core::i18n::fa;
use std::sync::Arc;

use axum::extract::State;
use pgb_services::Ctx;
use pgb_services::theme::pack::{self, APPLY_MODES, PackError, PackSelection, ThemePackError, error_text};
use pgb_telegram::ParseMode;
use pgb_telegram::client::{FileMessage, FileSource};
use serde_json::{Map, Value, json};

use crate::auth::panel;
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::theme_pack::{
    ThemePackApplyRequest, ThemePackApplyResponse, ThemePackCreateRequest, ThemePackCurrentRequest,
    ThemePackDetailResponse, ThemePackIdRequest, ThemePackOverviewResponse, ThemePackPreviewRequest,
    ThemePackPreviewResponse, ThemePackSaveRequest, ThemePackSaveResponse,
};
use crate::panel_ops::content::audit;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/panel/theme-packs", overview)
        .post("/panel/theme-packs/create", create_from_current)
        .post("/panel/theme-packs/get", get_pack)
        .post("/panel/theme-packs/save", save_pack)
        .post("/panel/theme-packs/delete", delete_pack)
        .post("/panel/theme-packs/send", send_pack)
        .post("/panel/theme-packs/preview", preview)
        .post("/panel/theme-packs/apply", apply)
        .post("/panel/theme-packs/undo", undo)
        .post("/panel/theme-packs/current", current_values)
}

fn done(message: &str) -> ActionResponse {
    ActionResponse {
        message: Some(message.to_string()),
        ..ActionResponse::default()
    }
}

fn into_map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn pack_code(err: ThemePackError) -> anyhow::Result<&'static str> {
    match err {
        ThemePackError::Pack(PackError(code)) => Ok(code),
        other => Err(other.into()),
    }
}

async fn resolve_pack(
    ctx: &Ctx,
    payload: &ThemePackPreviewRequest,
) -> anyhow::Result<Result<(Value, Option<i64>), &'static str>> {
    if let Some(pack_id) = payload.pack_id {
        return Ok(match pack::get_pack(ctx, pack_id).await? {
            Some((_, data)) => Ok((data, Some(pack_id))),
            None => Err("not_found"),
        });
    }
    Ok(match &payload.pack {
        Some(data) => Ok((Value::Object(data.clone()), None)),
        None => Err("no_source"),
    })
}

async fn overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<ThemePackOverviewResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, payload, |_| async {
        let inventory = pack::inventory(state).await?;
        Ok(ThemePackOverviewResponse {
            packs: pack::list_packs(state).await?,
            texts: inventory.texts,
            buttons: inventory.buttons,
            text_sections: inventory.text_sections,
            button_sections: inventory.button_sections,
            layout_customized: inventory.layout_customized,
            last_import: inventory.last_import,
            ..ThemePackOverviewResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn create_from_current(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<ThemePackCreateRequest>,
) -> ApiResult<Json<ThemePackSaveResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let data = pack::build_pack(
            state,
            PackSelection {
                name: &payload.name,
                text_keys: &payload.text_keys,
                button_keys: &payload.button_keys,
                include_layout: payload.include_layout,
                include_icons: payload.include_icons,
                include_defaults: payload.include_defaults,
            },
        )
        .await?;
        let result =
            match pack::save_pack(state, &data, None, &payload.name, Some(actor.user_id), false).await {
                Ok(result) => result,
                Err(err) => {
                    return Ok(ThemePackSaveResponse::failure(error_text(pack_code(err)?)));
                }
            };
        if let Some(code) = result.error {
            return Ok(ThemePackSaveResponse::failure(error_text(code)));
        }
        audit(
            state,
            &actor,
            "theme_pack_create",
            Some("theme_pack"),
            result.pack_id.map(|id| id.to_string()),
            Some(Value::Object(pack::pack_counts(&data))),
        )
        .await;
        Ok(ThemePackSaveResponse {
            message: Some(fa("api_theme_packs.created").into()),
            pack_id: result.pack_id,
            ..ThemePackSaveResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn get_pack(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<ThemePackIdRequest>,
) -> ApiResult<Json<ThemePackDetailResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |_| async {
        let Some((entry, data)) = pack::get_pack(state, payload.pack_id).await? else {
            return Ok(ThemePackDetailResponse::failure(error_text("not_found")));
        };
        Ok(ThemePackDetailResponse {
            file_name: pack::pack_file_name(&entry.name),
            pack: Some(entry),
            data: into_map(data),
            ..ThemePackDetailResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn save_pack(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<ThemePackSaveRequest>,
) -> ApiResult<Json<ThemePackSaveResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let result = match pack::save_pack(
            state,
            &Value::Object(payload.pack.clone()),
            payload.pack_id,
            &payload.name,
            Some(actor.user_id),
            payload.strict,
        )
        .await
        {
            Ok(result) => result,
            Err(err) => return Ok(ThemePackSaveResponse::failure(error_text(pack_code(err)?))),
        };
        if let Some(code) = result.error {
            return Ok(ThemePackSaveResponse {
                dropped: result.dropped,
                ..ThemePackSaveResponse::failure(error_text(code))
            });
        }
        let action = if payload.pack_id.is_some_and(|id| id != 0) {
            "theme_pack_update"
        } else {
            "theme_pack_import"
        };
        audit(
            state,
            &actor,
            action,
            Some("theme_pack"),
            result.pack_id.map(|id| id.to_string()),
            Some(json!({ "dropped": result.dropped.len() })),
        )
        .await;
        Ok(ThemePackSaveResponse {
            message: Some(fa("api_theme_packs.saved").into()),
            pack_id: result.pack_id,
            dropped: result.dropped,
            ..ThemePackSaveResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn delete_pack(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<ThemePackIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        if !pack::delete_pack(state, payload.pack_id).await? {
            return Ok(ActionResponse::failure(error_text("not_found")));
        }
        audit(
            state,
            &actor,
            "theme_pack_delete",
            Some("theme_pack"),
            Some(payload.pack_id.to_string()),
            None,
        )
        .await;
        Ok(done(fa("api_theme_packs.deleted")))
    })
    .await?;
    Ok(Json(response))
}

async fn send_pack(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<ThemePackIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some((entry, data)) = pack::get_pack(state, payload.pack_id).await? else {
            return Ok(ActionResponse::failure(error_text("not_found")));
        };
        let mut message = FileMessage::new(
            FileSource::Bytes {
                name: Some(pack::pack_file_name(&entry.name)),
                data: Arc::new(pack::pack_to_json(&data).into_bytes()),
            },
            pack::share_caption(&entry),
            ParseMode::CustomMarkdown,
        );
        message.force_document = true;
        if let Err(err) = state.tg.send_file(actor.user_id, &message).await {
            tracing::error!("panel: theme pack delivery failed: {err}");
            return Ok(ActionResponse::failure(fa("api_theme_packs.file_not_sent")));
        }
        audit(
            state,
            &actor,
            "theme_pack_send",
            Some("theme_pack"),
            Some(payload.pack_id.to_string()),
            None,
        )
        .await;
        Ok(done(fa("api_theme_packs.file_sent")))
    })
    .await?;
    Ok(Json(response))
}

async fn preview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<ThemePackPreviewRequest>,
) -> ApiResult<Json<ThemePackPreviewResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |_| async {
        let (data, _) = match resolve_pack(state, payload).await? {
            Ok(found) => found,
            Err(code) => return Ok(ThemePackPreviewResponse::failure(error_text(code))),
        };
        let parsed = match pack::preview(state, &data).await {
            Ok(parsed) => parsed,
            Err(err) => {
                return Ok(ThemePackPreviewResponse::failure(error_text(pack_code(err)?)));
            }
        };
        Ok(ThemePackPreviewResponse {
            name: parsed.name,
            source: parsed.source,
            items: parsed.items,
            ..ThemePackPreviewResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn apply(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<ThemePackApplyRequest>,
) -> ApiResult<Json<ThemePackApplyResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.source.auth, |actor| async move {
        if !APPLY_MODES.contains(&payload.mode.as_str()) {
            return Ok(ThemePackApplyResponse::failure(error_text("bad_mode")));
        }
        let (data, pack_id) = match resolve_pack(state, &payload.source).await? {
            Ok(found) => found,
            Err(code) => return Ok(ThemePackApplyResponse::failure(error_text(code))),
        };
        let result = match pack::apply(
            state,
            &data,
            payload.item_ids.as_deref(),
            Some(actor.user_id),
            &payload.mode,
            pack_id,
        )
        .await
        {
            Ok(result) => result,
            Err(err) => return Ok(ThemePackApplyResponse::failure(error_text(pack_code(err)?))),
        };
        let Some(import_id) = result.import_id else {
            return Ok(ThemePackApplyResponse {
                message: Some(fa("api_theme_packs.nothing_to_apply").into()),
                ..ThemePackApplyResponse::default()
            });
        };
        audit(
            state,
            &actor,
            "theme_pack_apply",
            Some("theme_pack"),
            pack_id.map(|id| id.to_string()),
            Some(json!({
                "import_id": import_id,
                "mode": payload.mode,
                "texts": result.texts,
                "buttons": result.buttons,
                "layout": result.layout,
                "reset": result.reset,
            })),
        )
        .await;
        Ok(ThemePackApplyResponse {
            message: Some(fa("api_theme_packs.applied").into()),
            applied: result.applied as i64,
            reset: result.reset as i64,
            import_id: Some(import_id),
            ..ThemePackApplyResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn undo(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, payload, |actor| async move {
        let Some(import_id) = pack::undo_last_import(state).await? else {
            return Ok(ActionResponse::failure(fa("api_theme_packs.nothing_to_undo")));
        };
        audit(
            state,
            &actor,
            "theme_pack_undo",
            Some("theme_pack"),
            Some(import_id.to_string()),
            None,
        )
        .await;
        Ok(done(fa("api_theme_packs.undone")))
    })
    .await?;
    Ok(Json(response))
}

async fn current_values(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<ThemePackCurrentRequest>,
) -> ApiResult<Json<ThemePackDetailResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |_| async {
        let data = pack::build_pack(
            state,
            PackSelection {
                name: "",
                text_keys: &payload.text_keys,
                button_keys: &payload.button_keys,
                include_layout: payload.include_layout,
                include_icons: true,
                include_defaults: true,
            },
        )
        .await?;
        Ok(ThemePackDetailResponse {
            data: into_map(data),
            ..ThemePackDetailResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}
