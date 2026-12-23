use pgb_core::i18n::{fa, fa_with};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use axum::extract::State;
use indexmap::IndexMap;
use parking_lot::Mutex;
use pgb_domain::models::HelpButton;
use pgb_domain::pyfmt::{py_round_ndigits, py_strip};
use pgb_domain::repo::{app_files, help_buttons, log_channels, settings};
use pgb_services::Ctx;
use pgb_services::help::{
    CapturedStatus, DownloadTarget, fetch_latest_release_assets, get_download_targets, matches_file_pattern,
    new_target_id, normalize_target, run_admin_app_files_sync, targets_to_value,
};
use pgb_services::theme::catalog::legacy_apps;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::auth::panel::{self, PanelActor};
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::help_buttons::{
    HELP_STYLE_OPTIONS, PanelHelpButton, PanelHelpButtonIdRequest, PanelHelpButtonSaveRequest,
    PanelHelpButtonSaveResponse, PanelHelpButtonsResponse, PanelHelpLayoutRequest, PanelHelpPreset,
    PanelHelpPresetsRequest, PanelHelpReleaseFile, PanelHelpReleaseRequest, PanelHelpReleaseResponse,
    PanelHelpSync, PanelHelpTarget, PanelHelpVersion, PanelHelpVersionDeleteRequest,
    PanelHelpVersionsResponse,
};
use crate::panel_ops::content::{audit, parse_icon};
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

const URL_PREFIXES: [&str; 3] = ["http://", "https://", "tg://"];
const RELEASE_CACHE_TTL: Duration = Duration::from_secs(300);
const APP_FILES_LOG_TYPE: &str = "app_files";

static REPO_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]{1,120}/[A-Za-z0-9_.-]{1,120}$").expect("static regex"));

#[derive(Default)]
struct ReleaseCache(Mutex<HashMap<String, CachedRelease>>);

type CachedRelease = (Instant, String, Vec<Value>);

#[derive(Default)]
struct SyncState {
    running: Mutex<bool>,
    summary: Arc<std::sync::Mutex<Option<String>>>,
}

impl SyncState {
    fn summary(&self) -> Option<String> {
        self.summary.lock().ok().and_then(|slot| slot.clone())
    }

    fn set_summary(&self, text: Option<String>) {
        if let Ok(mut slot) = self.summary.lock() {
            *slot = text;
        }
    }
}

pub fn router() -> Router {
    Router::new()
        .post("/panel/help-buttons", help_buttons_overview)
        .post("/panel/help-buttons/layout", save_help_layout)
        .post("/panel/help-buttons/save", save_help_button)
        .post("/panel/help-buttons/delete", delete_help_button)
        .post("/panel/help-buttons/presets", add_help_presets)
        .post("/panel/help-buttons/release", help_release_files)
        .post("/panel/help-buttons/sync", run_help_sync)
        .post("/panel/help-buttons/versions", help_versions)
        .post("/panel/help-buttons/versions/delete", delete_help_version)
}

fn done(message: impl Into<String>) -> ActionResponse {
    ActionResponse {
        message: Some(message.into()),
        ..ActionResponse::default()
    }
}

fn truthy(value: Option<&str>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

fn kind_of(button: &HelpButton) -> &'static str {
    if !truthy(button.callback_key.as_deref()) {
        "link"
    } else if truthy(button.repo_owner.as_deref()) || truthy(button.repo_name.as_deref()) {
        "app"
    } else {
        "text"
    }
}

fn target_out(target: DownloadTarget) -> PanelHelpTarget {
    PanelHelpTarget {
        id: target.id,
        button_text: target.button_text,
        button_style: target.button_style.filter(|s| !s.is_empty()),
        button_icon: target.button_icon.map(|icon| icon.to_string()),
        patterns: target.patterns,
    }
}

fn button_out(button: &HelpButton) -> anyhow::Result<PanelHelpButton> {
    let kind = kind_of(button);
    let is_app = kind == "app";
    let repo = is_app.then(|| {
        format!(
            "{}/{}",
            button.repo_owner.as_deref().unwrap_or(""),
            button.repo_name.as_deref().unwrap_or("")
        )
    });
    let targets = if is_app {
        get_download_targets(button)?
            .into_iter()
            .map(target_out)
            .collect()
    } else {
        Vec::new()
    };
    let has_categories = button
        .categories
        .as_ref()
        .is_some_and(pgb_domain::db::json_truthy);
    Ok(PanelHelpButton {
        id: button.id,
        number: button.button_number,
        kind: kind.to_string(),
        text: py_strip(button.button_text.as_deref().unwrap_or("")).to_string(),
        style: button.button_style.clone().filter(|s| !s.is_empty()),
        icon: button.button_icon,
        url: if kind == "link" {
            button.button_url.clone()
        } else {
            None
        },
        callback_key: button.callback_key.clone(),
        repo,
        ios_url: button.ios_url.clone(),
        targets,
        legacy_categories: is_app && button.download_targets.is_none() && has_categories,
        custom_message: if kind == "text" {
            button.custom_message.clone()
        } else {
            None
        },
    })
}

fn layout_of(buttons: &[HelpButton]) -> Vec<Vec<i64>> {
    let mut sorted: Vec<&HelpButton> = buttons.iter().collect();
    sorted.sort_by_key(|button| button.button_number);
    let mut rows: Vec<Vec<i64>> = Vec::new();
    let mut prev: Option<i64> = None;
    for button in sorted {
        if prev.is_none_or(|p| button.button_number != p + 1) {
            rows.push(Vec::new());
        }
        if let Some(row) = rows.last_mut() {
            row.push(button.id);
        }
        prev = Some(button.button_number);
    }
    rows
}

async fn sync_state_out(state: &ApiState) -> anyhow::Result<PanelHelpSync> {
    let destination = log_channels::get_log_channel_destination(&state.app.db, APP_FILES_LOG_TYPE).await?;
    let sync = state.local::<SyncState>();
    let running = *sync.running.lock();
    Ok(PanelHelpSync {
        running,
        last_summary: sync.summary(),
        log_channel_set: destination.is_some(),
    })
}

fn style_value(raw: Option<&str>) -> String {
    let value = py_strip(raw.unwrap_or(""));
    if HELP_STYLE_OPTIONS.contains(&value) && value != "none" {
        value.to_string()
    } else {
        String::new()
    }
}

fn normalize_url(raw: &str) -> Option<String> {
    let mut url = py_strip(raw).to_string();
    if url.starts_with("t.me/") {
        url = format!("https://{url}");
    }
    (URL_PREFIXES.iter().any(|p| url.starts_with(p)) && url.chars().count() > 8).then_some(url)
}

fn clean_targets(targets: &[PanelHelpTarget]) -> Result<Vec<DownloadTarget>, String> {
    let mut cleaned = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (index, target) in targets.iter().enumerate() {
        let text = py_strip(&target.button_text);
        if text.is_empty() {
            return Err(fa_with(
                "api_help.download_text_empty",
                &[("number", &(index + 1))],
            ));
        }
        let patterns: Vec<Value> = target
            .patterns
            .iter()
            .map(|p| py_strip(p))
            .filter(|p| !p.is_empty())
            .map(|p| json!(p))
            .collect();
        if patterns.is_empty() {
            return Err(fa_with("api_help.download_without_pattern", &[("text", &text)]));
        }
        let Ok(icon) = parse_icon(target.button_icon.as_deref().unwrap_or("")) else {
            return Err(fa_with("api_help.download_bad_emoji", &[("text", &text)]));
        };
        let mut target_id: String = target
            .id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect();
        if target_id.is_empty() || seen.contains(&target_id) {
            target_id = new_target_id();
        }
        seen.insert(target_id.clone());
        let style = style_value(target.button_style.as_deref());
        let mut raw = Map::new();
        raw.insert("id".into(), json!(target_id));
        raw.insert("button_text".into(), json!(text));
        raw.insert(
            "button_style".into(),
            if style.is_empty() {
                Value::Null
            } else {
                json!(style)
            },
        );
        raw.insert("button_icon".into(), json!(icon));
        raw.insert("patterns".into(), Value::Array(patterns));
        cleaned.push(normalize_target(&raw, index).map_err(|err| err.0)?);
    }
    Ok(cleaned)
}

fn random_hex(bytes: usize) -> String {
    (0..bytes)
        .map(|_| format!("{:02x}", rand::random::<u8>()))
        .collect()
}

async fn new_callback_key(ctx: &Ctx, text: &str) -> String {
    let base: String = text
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .take(24)
        .collect();
    let base = if base.is_empty() {
        format!("app{}", random_hex(3))
    } else {
        base
    };
    let mut key = base.clone();
    while help_buttons::download_app_get_by_callback_key(&ctx.app.db, &key)
        .await
        .is_some()
    {
        key = format!("{base}{}", random_hex(2));
    }
    key
}

fn clean_repo(raw: &str) -> String {
    let repo = py_strip(raw);
    let repo = repo.strip_prefix("https://github.com/").unwrap_or(repo);
    repo.trim_matches('/').to_string()
}

async fn release(state: &ApiState, repo: &str, refresh: bool) -> Option<(String, Vec<Value>)> {
    let cache_key = repo.to_lowercase();
    let cache = state.local::<ReleaseCache>();
    if !refresh
        && let Some((at, tag, assets)) = cache.0.lock().get(&cache_key)
        && at.elapsed() < RELEASE_CACHE_TTL
    {
        return Some((tag.clone(), assets.clone()));
    }
    let (owner, name) = repo.split_once('/')?;
    let token = state.app.config.github_token.expose().to_string();
    let (tag, assets) = fetch_latest_release_assets(owner, name, &token).await?;
    cache
        .0
        .lock()
        .insert(cache_key, (Instant::now(), tag.clone(), assets.clone()));
    Some((tag, assets))
}

async fn help_buttons_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelHelpButtonsResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, payload, |_| async {
        let buttons = help_buttons::get_all_buttons(&state.app.db).await;
        let sync = sync_state_out(state).await?;
        let setting = settings::get_settings(&state.app.db).await;
        let existing: HashSet<String> = buttons
            .iter()
            .map(|b| b.callback_key.as_deref().unwrap_or("").to_lowercase())
            .collect();
        let presets = legacy_apps()
            .iter()
            .filter(|app| !existing.contains(&app.key.to_lowercase()))
            .map(|app| PanelHelpPreset {
                key: app.key.clone(),
                name: app.display_name.clone().unwrap_or_else(|| app.key.clone()),
                repo: format!("{}/{}", app.repo_owner, app.repo_name),
            })
            .collect();
        Ok(PanelHelpButtonsResponse {
            buttons: buttons.iter().map(button_out).collect::<anyhow::Result<_>>()?,
            layout: layout_of(&buttons),
            presets,
            sync,
            premium_emoji_enabled: setting.as_deref().is_some_and(|s| s.flag("premium_emoji_status")),
            ..PanelHelpButtonsResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn save_help_layout(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelHelpLayoutRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        if payload.layout.iter().any(|row| row.len() > 8) {
            return Ok(ActionResponse::failure(fa("api_help.row_too_long")));
        }
        let rows: Vec<Vec<i64>> = payload
            .layout
            .iter()
            .filter(|row| !row.is_empty())
            .cloned()
            .collect();
        let ok = help_buttons::apply_layout(&state.app.db, &rows).await;
        audit(
            state,
            &actor,
            "help_layout_update",
            Some("help_buttons"),
            None,
            Some(json!({ "rows": rows.len() })),
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_common.layout_not_saved")));
        }
        Ok(done(fa("api_help.layout_saved")))
    })
    .await?;
    Ok(Json(response))
}

async fn save_help_button(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelHelpButtonSaveRequest>,
) -> ApiResult<Json<PanelHelpButtonSaveResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let fail = |message: &str| Ok(PanelHelpButtonSaveResponse::failure(message));
        let db = &state.app.db;
        let text = py_strip(&payload.text).to_string();
        if text.is_empty() {
            return fail(fa("api_help.button_text_required"));
        }
        let style = style_value(Some(&payload.style));
        let Ok(icon) = parse_icon(&payload.icon) else {
            return fail(fa("api_common.bad_emoji_id"));
        };

        let mut existing: Option<HelpButton> = None;
        if let Some(id) = payload.id {
            let Some(found) = help_buttons::get_by_id(db, id).await else {
                return fail(fa("api_help.button_not_found"));
            };
            if kind_of(&found) != payload.kind {
                return fail(fa("api_help.button_type_locked"));
            }
            existing = Some(found);
        }
        let mut button_id = existing.as_ref().map(|b| b.id);

        match payload.kind.as_str() {
            "link" => {
                let Some(url) = normalize_url(&payload.url) else {
                    return fail(fa("api_help.bad_link"));
                };
                let number = match &existing {
                    Some(button) => button.button_number,
                    None => help_buttons::next_row_number(db).await,
                };
                let ok = help_buttons::set_button(
                    db,
                    number,
                    Some(&text),
                    Some(&url),
                    Some(&style),
                    icon,
                    icon.is_none(),
                )
                .await;
                if !ok {
                    return fail(fa("api_common.button_not_saved"));
                }
                if button_id.is_none() {
                    button_id = help_buttons::get_button(db, number).await.map(|b| b.id);
                }
            }
            "app" => {
                let repo = clean_repo(&payload.repo);
                if !REPO_RE.is_match(&repo) {
                    return fail(fa("api_help.repo_format"));
                }
                let (owner, name) = repo.split_once('/').unwrap_or((repo.as_str(), ""));
                let mut ios_url = String::new();
                if !py_strip(&payload.ios_url).is_empty() {
                    match normalize_url(&payload.ios_url) {
                        Some(url) => ios_url = url,
                        None => return fail(fa("api_help.bad_ios_link")),
                    }
                }
                let targets = match clean_targets(&payload.targets) {
                    Ok(targets) => targets_to_value(&targets),
                    Err(message) => return fail(&message),
                };
                let app_id = match button_id {
                    Some(id) => id,
                    None => {
                        let number = help_buttons::next_row_number(db).await;
                        let callback_key = new_callback_key(state, &text).await;
                        let Some(created) = help_buttons::download_app_create(
                            db,
                            &text,
                            &callback_key,
                            owner,
                            name,
                            &Value::Object(Map::new()),
                            None,
                            (!ios_url.is_empty()).then_some(ios_url.as_str()),
                            Some(&targets),
                        )
                        .await
                        else {
                            return fail(fa("api_help.app_not_created"));
                        };
                        help_buttons::set_button_number(db, created.id, number).await;
                        button_id = Some(created.id);
                        created.id
                    }
                };
                let ok = help_buttons::download_app_update(
                    db,
                    app_id,
                    help_buttons::DownloadAppUpdate {
                        button_text: Some(&text),
                        repo_owner: Some(owner),
                        repo_name: Some(name),
                        ios_url: Some(&ios_url),
                        download_targets: Some(&targets),
                        button_style: Some(&style),
                        button_icon: icon,
                        clear_icon: icon.is_none(),
                        ..Default::default()
                    },
                )
                .await;
                if !ok {
                    return fail(fa("api_help.app_not_saved"));
                }
            }
            _ => {
                let message = py_strip(&payload.custom_message).to_string();
                if message.is_empty() {
                    return fail(fa("api_help.message_required"));
                }
                let app_id = match button_id {
                    Some(id) => id,
                    None => {
                        let number = help_buttons::next_row_number(db).await;
                        let callback_key = new_callback_key(state, &text).await;
                        let Some(created) =
                            help_buttons::download_app_create_text_only(db, &text, &callback_key, &message)
                                .await
                        else {
                            return fail(fa("api_help.button_not_created"));
                        };
                        help_buttons::set_button_number(db, created.id, number).await;
                        button_id = Some(created.id);
                        created.id
                    }
                };
                let ok = help_buttons::download_app_update(
                    db,
                    app_id,
                    help_buttons::DownloadAppUpdate {
                        button_text: Some(&text),
                        custom_message: Some(&message),
                        button_style: Some(&style),
                        button_icon: icon,
                        clear_icon: icon.is_none(),
                        ..Default::default()
                    },
                )
                .await;
                if !ok {
                    return fail(fa("api_common.button_not_saved"));
                }
            }
        }

        let action = if existing.is_none() {
            "help_button_create"
        } else {
            "help_button_update"
        };
        audit(
            state,
            &actor,
            action,
            Some("help_button"),
            Some(button_id.map_or_else(|| "None".to_string(), |id| id.to_string())),
            Some(json!({ "kind": payload.kind, "text": text })),
        )
        .await;
        Ok(PanelHelpButtonSaveResponse {
            message: Some(fa("api_common.button_saved").into()),
            id: button_id,
            ..PanelHelpButtonSaveResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn delete_help_button(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelHelpButtonIdRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let db = &state.app.db;
        let Some(button) = help_buttons::get_by_id(db, payload.id).await else {
            return Ok(ActionResponse::failure(fa("api_help.button_not_found")));
        };
        let ok = if truthy(button.callback_key.as_deref()) {
            help_buttons::download_app_delete(db, button.id).await
        } else {
            help_buttons::delete_button(db, button.button_number).await
        };
        audit(
            state,
            &actor,
            "help_button_delete",
            Some("help_button"),
            Some(button.id.to_string()),
            Some(json!({ "text": button.button_text })),
        )
        .await;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_help.button_not_deleted")));
        }
        Ok(done(fa("api_help.button_deleted")))
    })
    .await?;
    Ok(Json(response))
}

async fn add_help_presets(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelHelpPresetsRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let db = &state.app.db;
        let wanted: HashSet<String> = payload.keys.iter().map(|k| k.to_lowercase()).collect();
        let mut added = 0;
        for app in legacy_apps() {
            let callback_key = app.key.to_lowercase();
            if !wanted.contains(&callback_key)
                || help_buttons::download_app_get_by_callback_key(db, &callback_key)
                    .await
                    .is_some()
            {
                continue;
            }
            let number = help_buttons::next_row_number(db).await;
            let Some(created) = help_buttons::download_app_create(
                db,
                app.display_name.as_deref().unwrap_or(&app.key),
                &callback_key,
                &app.repo_owner,
                &app.repo_name,
                &app.categories,
                app.default_file.as_deref(),
                None,
                None,
            )
            .await
            else {
                continue;
            };
            help_buttons::set_button_number(db, created.id, number).await;
            added += 1;
        }
        audit(
            state,
            &actor,
            "help_presets_add",
            Some("help_buttons"),
            None,
            Some(json!({ "added": added })),
        )
        .await;
        if added == 0 {
            return Ok(ActionResponse::failure(fa("api_help.no_app_added")));
        }
        Ok(done(fa_with("api_help.apps_added", &[("added", &added)])))
    })
    .await?;
    Ok(Json(response))
}

async fn help_release_files(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelHelpReleaseRequest>,
) -> ApiResult<Json<PanelHelpReleaseResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |_| async {
        let repo = clean_repo(&payload.repo);
        if !REPO_RE.is_match(&repo) {
            return Ok(PanelHelpReleaseResponse::failure(fa("api_help.repo_format")));
        }
        let Some((tag, assets)) = release(state, &repo, payload.refresh).await else {
            return Ok(PanelHelpReleaseResponse::failure(fa("api_help.release_not_read")));
        };
        let targets: Vec<(&str, Vec<&str>)> = payload
            .targets
            .iter()
            .map(|t| {
                let patterns = t
                    .patterns
                    .iter()
                    .map(|p| py_strip(p))
                    .filter(|p| !p.is_empty())
                    .collect();
                (t.id.as_str(), patterns)
            })
            .collect();
        let mut matches: IndexMap<String, i64> = IndexMap::new();
        for (target_id, _) in &targets {
            matches.entry(target_id.to_string()).or_insert(0);
        }
        let mut files = Vec::new();
        for asset in &assets {
            let name = asset.get("name").and_then(Value::as_str).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let mut owner: Option<String> = None;
            for (target_id, patterns) in &targets {
                if patterns.iter().any(|p| matches_file_pattern(name, p)) {
                    *matches.entry(target_id.to_string()).or_insert(0) += 1;
                    // The bot sends each file with the first target that matches it.
                    owner.get_or_insert_with(|| target_id.to_string());
                }
            }
            let size = asset.get("size").and_then(Value::as_f64).unwrap_or(0.0);
            files.push(PanelHelpReleaseFile {
                name: name.to_string(),
                size_mb: py_round_ndigits(size / (1024.0 * 1024.0), 2),
                target_id: owner,
            });
        }
        Ok(PanelHelpReleaseResponse {
            tag,
            files,
            matches,
            ..PanelHelpReleaseResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn run_sync(ctx: Ctx, sync: Arc<SyncState>) {
    let status = CapturedStatus(Arc::clone(&sync.summary));
    if let Err(err) = run_admin_app_files_sync(&ctx, &status).await {
        tracing::error!("panel: help app files sync failed: {err:#}");
        sync.set_summary(Some(fa("api_help.sync_failed").into()));
    }
    *sync.running.lock() = false;
}

async fn run_help_sync(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, payload, |actor: PanelActor| async move {
        let sync = state.local::<SyncState>();
        if *sync.running.lock() {
            return Ok(ActionResponse::failure(fa("api_help.sync_running")));
        }
        let destination =
            log_channels::get_log_channel_destination(&state.app.db, APP_FILES_LOG_TYPE).await?;
        if destination.is_none() {
            return Ok(ActionResponse::failure(fa("api_help.files_channel_missing")));
        }
        *sync.running.lock() = true;
        sync.set_summary(None);
        tokio::spawn(run_sync(state.ctx().clone(), Arc::clone(&sync)));
        audit(state, &actor, "help_sync_run", Some("help_buttons"), None, None).await;
        Ok(done(fa("api_help.sync_started")))
    })
    .await?;
    Ok(Json(response))
}

async fn app_or_none(ctx: &Ctx, app_id: i64) -> Option<HelpButton> {
    help_buttons::download_app_get_by_id(&ctx.app.db, app_id)
        .await
        .filter(|app| truthy(app.callback_key.as_deref()))
}

async fn help_versions(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelHelpButtonIdRequest>,
) -> ApiResult<Json<PanelHelpVersionsResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |_| async {
        let Some(app) = app_or_none(state, payload.id).await else {
            return Ok(PanelHelpVersionsResponse::failure(fa("api_help.app_not_found")));
        };
        let key = app.callback_key.unwrap_or_default();
        let mut grouped: IndexMap<String, Vec<String>> = IndexMap::new();
        for record in app_files::get_app_files_by_key(&state.app.db, &key).await? {
            let tag = record
                .tag_name
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| fa("api_help.no_version").to_string());
            grouped.entry(tag).or_default().push(record.file_name);
        }
        Ok(PanelHelpVersionsResponse {
            versions: grouped
                .into_iter()
                .map(|(tag, files)| PanelHelpVersion {
                    tag,
                    count: files.len() as i64,
                    files,
                })
                .collect(),
            ..PanelHelpVersionsResponse::default()
        })
    })
    .await?;
    Ok(Json(response))
}

async fn delete_help_version(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelHelpVersionDeleteRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let payload = &payload;
    let response = panel::run(state, &caller, &payload.auth, |actor| async move {
        let Some(app) = app_or_none(state, payload.id).await else {
            return Ok(ActionResponse::failure(fa("api_help.app_not_found")));
        };
        let db = &state.app.db;
        let key = app.callback_key.clone().unwrap_or_default();
        let tag = py_strip(&payload.tag).to_string();
        let deleted: u64 = if tag.is_empty() {
            app_files::delete_app_files_by_key(db, &key).await?
        } else {
            let mut deleted = 0;
            for record in app_files::get_app_files_by_key(db, &key).await? {
                let record_tag = record
                    .tag_name
                    .as_deref()
                    .filter(|t| !t.is_empty())
                    .unwrap_or(fa("api_help.no_version"));
                if record_tag == tag && app_files::delete_app_file(db, record.id).await? {
                    deleted += 1;
                }
            }
            deleted
        };
        let shown_tag = if tag.is_empty() { "*" } else { tag.as_str() };
        audit(
            state,
            &actor,
            "help_versions_delete",
            Some("help_button"),
            Some(app.id.to_string()),
            Some(json!({ "tag": shown_tag, "deleted": deleted })),
        )
        .await;
        Ok(done(fa_with("api_help.files_deleted", &[("deleted", &deleted)])))
    })
    .await?;
    Ok(Json(response))
}
