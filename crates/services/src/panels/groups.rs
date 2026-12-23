use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use pgb_core::i18n::{fa, tr};
use pgb_domain::crypto::encrypt_data;
use pgb_domain::models::Panels;
use pgb_domain::pyfmt::json_dumps_unicode;
use pgb_domain::repo::{panels as panels_repo, secrets};
use pgb_panel::auth::{TokenError, verify_panel_password, verify_panel_token};
use pgb_panel::{PanelError, PanelType};
use rand::Rng;
use serde_json::{Value, json};

use super::auth::authenticator;
use crate::Ctx;
use crate::billing::panel_tools::resolve_panel_group_ids;
use crate::billing::user_state::{clear_user, get_data, set_step};
use crate::payments::support::py_int;

pub const AUTH_PASSWORD: &str = "password";
pub const AUTH_API_KEY: &str = "api_key";
pub const PANEL_AUTH_PLACEHOLDER_USERNAME: &str = "-";

pub type GroupList = Vec<(i64, String)>;

const CACHE_TTL: Duration = Duration::from_secs(600);

type CacheKey = (String, i64, Option<i64>);

fn cache() -> &'static Mutex<HashMap<CacheKey, (GroupList, Instant)>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, (GroupList, Instant)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn key(context: &str, user_id: i64, panel_code: Option<i64>) -> CacheKey {
    (context.to_string(), user_id, panel_code)
}

pub fn cache_panel_groups(context: &str, user_id: i64, groups: &GroupList, panel_code: Option<i64>) {
    let now = Instant::now();
    let mut guard = cache().lock().unwrap_or_else(|poison| poison.into_inner());
    guard.retain(|_, (_, ts)| now.duration_since(*ts) <= CACHE_TTL);
    guard.insert(key(context, user_id, panel_code), (groups.clone(), now));
}

pub fn get_cached_panel_groups(context: &str, user_id: i64, panel_code: Option<i64>) -> GroupList {
    let mut guard = cache().lock().unwrap_or_else(|poison| poison.into_inner());
    let cache_key = key(context, user_id, panel_code);
    match guard.get(&cache_key) {
        None => Vec::new(),
        Some((_, ts)) if ts.elapsed() > CACHE_TTL => {
            guard.remove(&cache_key);
            Vec::new()
        }
        Some((groups, _)) => groups.clone(),
    }
}

pub fn clear_cached_panel_groups(context: &str, user_id: i64, panel_code: Option<i64>) {
    let mut guard = cache().lock().unwrap_or_else(|poison| poison.into_inner());
    guard.remove(&key(context, user_id, panel_code));
}

pub fn serialize_group_ids(group_ids: &[i64]) -> Option<String> {
    if group_ids.is_empty() {
        return None;
    }
    let unique: BTreeSet<i64> = group_ids.iter().copied().collect();
    Some(json_dumps_unicode(&json!(unique.into_iter().collect::<Vec<_>>())))
}

pub fn step_data_to_group_ids(data: &Value) -> Vec<i64> {
    match data {
        Value::Null | Value::Bool(_) => Vec::new(),
        Value::Number(_) => py_int(data).into_iter().collect(),
        Value::Array(items) => items.iter().filter_map(py_int).collect(),
        Value::String(text) => {
            let text = text.trim();
            if text.starts_with('[')
                && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text)
            {
                return items.iter().filter_map(py_int).collect();
            }
            text.split(',')
                .map(str::trim)
                .filter(|part| part.chars().all(|c| c.is_ascii_digit()))
                .filter_map(|part| part.parse().ok())
                .collect()
        }
        Value::Object(_) => Vec::new(),
    }
}

pub fn groups_to_value(groups: &GroupList) -> Value {
    Value::Array(groups.iter().map(|(gid, name)| json!([gid, name])).collect())
}

pub async fn get_add_panel_groups_from_redis(ctx: &Ctx, user_id: i64) -> GroupList {
    let data = get_data(ctx, user_id, "panel_add_groups_list").await;
    let raw = match data {
        Value::Array(items) => items,
        Value::String(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Array(items)) => items,
            _ => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    raw.iter()
        .filter_map(|item| {
            let [gid, name, ..] = item.as_array()?.as_slice() else {
                return None;
            };
            Some((py_int(gid)?, crate::payments::support::py_str(name)))
        })
        .collect()
}

pub fn build_group_list_text(groups: &GroupList) -> String {
    if groups.is_empty() {
        return tr("panel_groups.none_defined", &[]);
    }
    groups
        .iter()
        .map(|(gid, name)| format!("- {name} (ID: {gid})"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn summarize_selected_groups(groups: &GroupList, selected_ids: &[i64]) -> String {
    if groups.is_empty() {
        return tr("panel_groups.none_defined", &[]);
    }
    if selected_ids.is_empty() || selected_ids.len() >= groups.len() {
        return tr("panel_groups.all", &[]);
    }
    let names: Vec<&str> = groups
        .iter()
        .filter(|(gid, _)| selected_ids.contains(gid))
        .map(|(_, name)| name.as_str())
        .collect();
    if names.is_empty() {
        tr("panel_groups.none_selected", &[])
    } else {
        names.join(fa("common.list_separator"))
    }
}

fn with_type_note(kind: PanelType, text: String) -> String {
    match kind {
        PanelType::PasarGuard => text,
        PanelType::Nx => format!("{text}\n\n{}", tr("panel_groups.nx_note", &[])),
        PanelType::Xui => format!("{text}\n\n{}", tr("panel_groups.xui_note", &[])),
    }
}

pub fn build_add_panel_group_message(kind: PanelType, groups: &GroupList, selected_ids: &[i64]) -> String {
    let text = tr(
        "panel_groups.add_panel",
        &[
            ("groups", &build_group_list_text(groups)),
            ("selected", &summarize_selected_groups(groups, selected_ids)),
        ],
    );
    with_type_note(kind, text)
}

pub fn build_change_panel_group_message(kind: PanelType, groups: &GroupList, selected_ids: &[i64]) -> String {
    let text = tr(
        "panel_groups.change_panel",
        &[
            ("groups", &build_group_list_text(groups)),
            ("selected", &summarize_selected_groups(groups, selected_ids)),
        ],
    );
    with_type_note(kind, text)
}

pub async fn fetch_panel_groups(ctx: &Ctx, panel: &Panels) -> Result<GroupList, PanelError> {
    let mut handle = super::auth::Panel::new(panel.clone());
    authenticator(ctx).fetch_groups(&mut handle.auth).await
}

pub async fn panel_group_ids(ctx: &Ctx, panel: &Panels) -> Result<Vec<i64>, PanelError> {
    let groups = fetch_panel_groups(ctx, panel).await?;
    Ok(resolve_panel_group_ids(panel, &groups))
}

pub enum CreatePanelError {
    Http(PanelError),
    MissingPermissions(Vec<&'static str>),
    Invalid(String),
    Other(anyhow::Error),
}

impl From<PanelError> for CreatePanelError {
    fn from(err: PanelError) -> Self {
        match err {
            PanelError::Status(_) => Self::Http(err),
            other => Self::Other(other.into()),
        }
    }
}

impl From<TokenError> for CreatePanelError {
    fn from(err: TokenError) -> Self {
        match err {
            TokenError::Panel(err) => err.into(),
            TokenError::MissingPermissions(missing) => Self::MissingPermissions(missing),
        }
    }
}

pub async fn get_add_panel_type(ctx: &Ctx, user_id: i64) -> PanelType {
    PanelType::parse(&state_text(&get_data(ctx, user_id, "panel_type").await)).unwrap_or_default()
}

fn state_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => crate::payments::support::py_str(other),
    }
}

pub async fn create_panel_with_group(
    ctx: &Ctx,
    user_id: i64,
    default_group_ids: Option<&[i64]>,
) -> Result<(Panels, Option<String>), CreatePanelError> {
    let panel_name = state_text(&get_data(ctx, user_id, "name").await);
    let panel_url = state_text(&get_data(ctx, user_id, "url").await);
    let kind = get_add_panel_type(ctx, user_id).await;
    let auth_type = match state_text(&get_data(ctx, user_id, "auth_type").await) {
        text if text.is_empty() => AUTH_PASSWORD.to_string(),
        text => text,
    };
    let mut panel_username = state_text(&get_data(ctx, user_id, "username").await);
    let panel_password = state_text(&get_data(ctx, user_id, "password").await);
    let api_key = state_text(&get_data(ctx, user_id, "api_key").await)
        .trim()
        .to_string();
    let http = authenticator(ctx).http().clone();

    let (panel_url, cookie, stored_password, client) = if auth_type == AUTH_API_KEY {
        if panel_name.is_empty() || panel_url.is_empty() || api_key.is_empty() {
            return Err(CreatePanelError::Invalid(tr(
                "panel_groups.panel_incomplete",
                &[],
            )));
        }
        let panel_url = panel_url.trim().to_string();
        let client = verify_panel_token(http, kind, &panel_url, &api_key).await?;
        panel_username = PANEL_AUTH_PLACEHOLDER_USERNAME.to_string();
        (panel_url, api_key.clone(), String::new(), client)
    } else {
        if panel_name.is_empty()
            || panel_url.is_empty()
            || panel_username.is_empty()
            || panel_password.is_empty()
        {
            return Err(CreatePanelError::Invalid(tr(
                "panel_groups.panel_incomplete",
                &[],
            )));
        }
        let panel_url = panel_url.trim().to_string();
        panel_username = panel_username.trim().to_string();
        let password = panel_password.trim().to_string();
        let (client, token) = verify_panel_password(http, &panel_url, &panel_username, &password).await?;
        let key = secrets::get_crypto_key().map_err(|err| CreatePanelError::Other(err.into()))?;
        (
            panel_url,
            token.expose().to_string(),
            encrypt_data(&password, &key),
            client,
        )
    };

    if let Some(ids) = default_group_ids.filter(|ids| !ids.is_empty()) {
        let groups = client.list_groups().await?;
        let missing = ids.iter().any(|gid| !groups.iter().any(|(id, _)| id == gid));
        if missing {
            return Err(CreatePanelError::Invalid(tr("panel_groups.groups_missing", &[])));
        }
    }

    let mut panel_code = None;
    for _ in 0..5 {
        let candidate = rand::rng().random_range(10000..=99999_i64);
        let existing = panels_repo::get_panel_by_code(&ctx.app.db, candidate)
            .await
            .map_err(|err| CreatePanelError::Other(err.into()))?;
        if existing.is_none() {
            panel_code = Some(candidate);
            break;
        }
    }
    let Some(panel_code) = panel_code else {
        return Err(CreatePanelError::Invalid(tr("panel_groups.no_unique_code", &[])));
    };

    let storage_value = default_group_ids.and_then(serialize_group_ids);
    let groups_value = storage_value.clone().map(Value::String);
    let new_panel = panels_repo::add_panel(
        &ctx.app.db,
        panel_code,
        &panel_name,
        Some(true),
        &panel_url,
        &panel_username,
        &stored_password,
        &cookie,
        None,
        groups_value.as_ref(),
        None,
        &auth_type,
        kind,
    )
    .await
    .map_err(|err| CreatePanelError::Other(err.into()))?;

    clear_user(ctx, user_id).await;
    set_step(ctx, user_id, "Menu_panels").await;
    Ok((new_panel, storage_value))
}
