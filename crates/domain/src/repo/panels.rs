use std::collections::HashMap;

use pgb_core::Db;
use pgb_core::panel_type::PanelType;
use serde_json::{Map, Value, json};

use crate::db::{
    self, ColKind, DbResult, Model, SqlValue, fetch_model, fetch_models, get_opt_i64_at, json_truthy, quote,
};
use crate::models::{BotText, Panels, PendingConfig, Service};
use crate::repo::services::{IntArg, py_int_str, py_isdigit, py_strip};

const JSON_SETTING_COLUMNS: [&str; 5] = [
    "button_settings",
    "subscription_settings",
    "test_settings",
    "renewal_settings",
    "feature_settings",
];

const LOCATIONS_MAX_ITEMS: usize = 50;
const LOCATION_MAX_LENGTH: usize = 48;

fn as_map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

pub fn default_button_settings() -> Map<String, Value> {
    as_map(json!({
        "time": true, "volume": true, "renew": true, "change_subscription": true,
        "other_links": true, "change_link": true, "copy_link": true, "qr": true,
        "transfer": true, "clients": true, "usage_chart": true, "info": true,
        "delete_service": true,
    }))
}

pub fn default_subscription_settings() -> Map<String, Value> {
    as_map(json!({
        "default_group_ids": [], "user_limit": null, "display_mode": "classic",
        "node_prefixes": [], "show_prefixes_in_locations": true, "locations_mode": "auto",
        "locations": [], "link_mode": "both", "single_config_link_indexes": "",
        "admin_login_path": "",
    }))
}

pub fn default_test_settings() -> Map<String, Value> {
    as_map(json!({"enabled": false, "volume_gb": 2.0, "duration_days": 3}))
}

pub fn default_renewal_settings() -> Map<String, Value> {
    as_map(json!({
        "webhook_notifications_enabled": false, "renew_volume_remaining_mode": false,
        "renew_time_add_mode": false, "expired_auto_delete_enabled": true,
        "expired_grace_days": 3,
    }))
}

const LEGACY_BUTTONS: [(&str, &str); 13] = [
    ("btn_zaman", "time"),
    ("btn_hajm", "volume"),
    ("btn_tamdid", "renew"),
    ("btn_change_sub", "change_subscription"),
    ("btn_other_links", "other_links"),
    ("btn_change_link", "change_link"),
    ("btn_copy_link", "copy_link"),
    ("btn_qr", "qr"),
    ("btn_transfer", "transfer"),
    ("btn_clients", "clients"),
    ("btn_usage_chart", "usage_chart"),
    ("btn_info", "info"),
    ("btn_del_service", "delete_service"),
];

fn legacy_field(key: &str) -> Option<(&'static str, &'static str)> {
    if let Some((_, json_key)) = LEGACY_BUTTONS.iter().find(|(attr, _)| *attr == key) {
        return Some(("button_settings", json_key));
    }
    Some(match key {
        "default_group_ids" => ("subscription_settings", "default_group_ids"),
        "user_limit" => ("subscription_settings", "user_limit"),
        "display_mode" => ("subscription_settings", "display_mode"),
        "node_prefixes" => ("subscription_settings", "node_prefixes"),
        "show_prefixes_in_locations" => ("subscription_settings", "show_prefixes_in_locations"),
        "locations_mode" => ("subscription_settings", "locations_mode"),
        "locations" => ("subscription_settings", "locations"),
        "subscription_link_mode" => ("subscription_settings", "link_mode"),
        "single_config_link_indexes" => ("subscription_settings", "single_config_link_indexes"),
        "admin_login_path" => ("subscription_settings", "admin_login_path"),
        "test_enabled" => ("test_settings", "enabled"),
        "test_volume_gb" => ("test_settings", "volume_gb"),
        "test_duration_days" => ("test_settings", "duration_days"),
        "webhook_notifications_enabled" => ("renewal_settings", "webhook_notifications_enabled"),
        "renew_volume_remaining_mode" => ("renewal_settings", "renew_volume_remaining_mode"),
        "renew_time_add_mode" => ("renewal_settings", "renew_time_add_mode"),
        "expired_auto_delete_enabled" => ("renewal_settings", "expired_auto_delete_enabled"),
        "expired_grace_days" => ("renewal_settings", "expired_grace_days"),
        _ => return None,
    })
}

fn merged(raw: &Value, defaults: Map<String, Value>) -> Map<String, Value> {
    let mut out = defaults;
    if let Value::Object(map) = raw {
        for (key, value) in map {
            out.insert(key.clone(), value.clone());
        }
    }
    out
}

fn defaults_for(column: &str) -> Map<String, Value> {
    match column {
        "button_settings" => default_button_settings(),
        "subscription_settings" => default_subscription_settings(),
        "test_settings" => default_test_settings(),
        "renewal_settings" => default_renewal_settings(),
        _ => Map::new(),
    }
}

fn stored_column<'a>(panel: &'a Panels, column: &str) -> &'a Value {
    match column {
        "button_settings" => &panel.button_settings,
        "subscription_settings" => &panel.subscription_settings,
        "test_settings" => &panel.test_settings,
        "renewal_settings" => &panel.renewal_settings,
        _ => &panel.feature_settings,
    }
}

fn py_int_value(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.trunc() as i64)
        }),
        Value::String(text) => py_int_str(text),
        _ => None,
    }
}

pub fn parse_group_ids_value(raw: &Value) -> Vec<i64> {
    match raw {
        Value::Array(items) => items.iter().filter_map(py_int_value).collect(),
        Value::String(text) => {
            let text = py_strip(text);
            if text.is_empty() {
                return Vec::new();
            }
            if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) {
                return parse_group_ids_value(&Value::Array(items));
            }
            text.split(',')
                .filter(|part| py_isdigit(py_strip(part)))
                .filter_map(py_int_str)
                .collect()
        }
        _ => Vec::new(),
    }
}

fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

fn parse_node_prefixes_value(raw: &Value) -> Vec<String> {
    match raw {
        Value::Array(items) => items
            .iter()
            .map(|item| py_strip(&py_str(item)).to_string())
            .filter(|item| !item.is_empty())
            .collect(),
        Value::String(text) => text
            .split(',')
            .map(|part| py_strip(part).to_string())
            .filter(|part| !part.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_locations_value(raw: &Value) -> Vec<String> {
    let parts: Vec<String> = match raw {
        Value::String(text) => text
            .replace(['\u{060c}', ','], "\n")
            .split('\n')
            .map(str::to_string)
            .collect(),
        Value::Array(items) => items.iter().map(py_str).collect(),
        _ => return Vec::new(),
    };
    let mut result: Vec<String> = Vec::new();
    for part in parts {
        let joined = part
            .split(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
            .filter(|piece| !piece.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let cut: String = joined.chars().take(LOCATION_MAX_LENGTH).collect();
        let item = py_strip(&cut).to_string();
        if !item.is_empty() && !result.contains(&item) {
            result.push(item);
        }
        if result.len() >= LOCATIONS_MAX_ITEMS {
            break;
        }
    }
    result
}

fn normalize_legacy_update_value(field: &str, value: Value) -> Value {
    match field {
        "default_group_ids" => json!(parse_group_ids_value(&value)),
        "node_prefixes" => json!(parse_node_prefixes_value(&value)),
        "locations" => json!(parse_locations_value(&value)),
        "single_config_link_indexes" if value.is_null() => Value::String(String::new()),
        _ => value,
    }
}

pub fn default_panel_json_settings(
    default_group_ids: Option<Vec<i64>>,
    user_limit: Option<i64>,
) -> Vec<(&'static str, Value)> {
    let mut subscription = default_subscription_settings();
    if let Some(ids) = default_group_ids {
        subscription.insert("default_group_ids".into(), json!(ids));
    }
    if let Some(limit) = user_limit {
        subscription.insert("user_limit".into(), json!(limit));
    }
    vec![
        ("button_settings", Value::Object(default_button_settings())),
        ("subscription_settings", Value::Object(subscription)),
        ("test_settings", Value::Object(default_test_settings())),
        ("renewal_settings", Value::Object(default_renewal_settings())),
        ("feature_settings", Value::Object(Map::new())),
    ]
}

pub fn resolve_panel_update_kwargs(
    panel: Option<&Panels>,
    kwargs: Vec<(&str, Value)>,
) -> Vec<(String, Value)> {
    let mut buffers: HashMap<&str, Map<String, Value>> = JSON_SETTING_COLUMNS
        .iter()
        .map(|column| {
            let buffer = match (panel, *column) {
                (Some(panel), "feature_settings") => as_map(panel.feature_settings.clone()),
                (Some(panel), column) => merged(stored_column(panel, column), defaults_for(column)),
                (None, column) => defaults_for(column),
            };
            (*column, buffer)
        })
        .collect();
    let mut direct: Vec<(String, Value)> = Vec::new();
    let mut touched: Vec<&'static str> = Vec::new();
    let touch = |column: &'static str, touched: &mut Vec<&'static str>| {
        if !touched.contains(&column) {
            touched.push(column);
        }
    };
    let set_direct = |direct: &mut Vec<(String, Value)>, key: &str, value: Value| match direct
        .iter_mut()
        .find(|(existing, _)| existing == key)
    {
        Some(entry) => entry.1 = value,
        None => direct.push((key.to_string(), value)),
    };
    for (key, value) in kwargs {
        if let Some(column) = JSON_SETTING_COLUMNS.iter().find(|c| **c == key) {
            touch(column, &mut touched);
            match value {
                Value::Object(map) => {
                    let buffer = buffers.get_mut(column).expect("known column");
                    if *column == "feature_settings" {
                        *buffer = map;
                    } else {
                        for (k, v) in map {
                            buffer.insert(k, v);
                        }
                    }
                }
                other => set_direct(&mut direct, key, other),
            }
            continue;
        }
        let Some((column, json_key)) = legacy_field(key) else {
            set_direct(&mut direct, key, value);
            continue;
        };
        let normalized = normalize_legacy_update_value(key, value);
        buffers
            .get_mut(column)
            .expect("known column")
            .insert(json_key.to_string(), normalized);
        touch(column, &mut touched);
    }
    for column in touched {
        if !direct.iter().any(|(key, _)| key == column) {
            let buffer = buffers.remove(column).unwrap_or_default();
            direct.push((column.to_string(), Value::Object(buffer)));
        }
    }
    direct
}

pub fn panel_user_limit(panel: &Panels) -> Option<i64> {
    let settings = merged(&panel.subscription_settings, default_subscription_settings());
    settings.get("user_limit").and_then(py_int_value)
}

pub fn panel_shop_sale_enabled(panel: &Panels) -> bool {
    if !panel.enable.unwrap_or(false) {
        return false;
    }
    match panel.feature_settings.get("sales") {
        Some(Value::Object(sales)) => sales.get("shop_enabled").is_none_or(json_truthy),
        _ => true,
    }
}

pub fn panel_shop_sale_flag(panel: &Panels) -> bool {
    match panel.feature_settings.get("sales") {
        Some(Value::Object(sales)) => sales.get("shop_enabled").is_none_or(json_truthy),
        _ => true,
    }
}

fn json_to_sql(kind: ColKind, value: &Value) -> SqlValue {
    match kind {
        ColKind::Json => SqlValue::json(value),
        ColKind::Int => SqlValue::Int(py_int_value(value).filter(|_| !value.is_null())),
        ColKind::Float => SqlValue::Float(value.as_f64()),
        ColKind::Bool => SqlValue::Bool(if value.is_null() {
            None
        } else {
            Some(json_truthy(value))
        }),
        _ => SqlValue::Text(match value {
            Value::Null => None,
            other => Some(py_str(other)),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn add_panel(
    db: &Db,
    code: i64,
    name: &str,
    enable: Option<bool>,
    base_url: &str,
    username: &str,
    password: &str,
    cookie: &str,
    tunnel_url: Option<&str>,
    default_group_ids: Option<&Value>,
    user_limit: Option<i64>,
    auth_type: &str,
    kind: PanelType,
) -> DbResult<Panels> {
    let group_ids = parse_group_ids_value(default_group_ids.unwrap_or(&Value::Null));
    let json_settings = default_panel_json_settings((!group_ids.is_empty()).then_some(group_ids), user_limit);
    let mut values: Vec<(&str, SqlValue)> = vec![
        ("code", code.into()),
        ("name", name.into()),
        ("enable", enable.into()),
        ("base_url", base_url.into()),
        ("username", username.into()),
        ("password", password.into()),
        ("cookie", cookie.into()),
        ("tunnel_url", tunnel_url.into()),
        ("auth_type", auth_type.into()),
        ("panel_type", kind.as_str().into()),
    ];
    values.extend(
        json_settings
            .iter()
            .map(|(column, value)| (*column, SqlValue::json(value))),
    );
    let mut tx = db.pool().begin().await?;
    db::insert::<Panels>(db, &mut tx, values).await?;
    let panel = fetch_model::<Panels>(db, &mut tx, "WHERE code = ?", vec![code.into()])
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    tx.commit().await?;
    Ok(panel)
}

pub async fn get_all_panels(db: &Db) -> DbResult<Vec<Panels>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<Panels>(db, &mut conn, "", vec![]).await
}

pub async fn get_all_panels_reverse(db: &Db) -> DbResult<Vec<Panels>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<Panels>(db, &mut conn, "ORDER BY code DESC", vec![]).await
}

pub async fn get_panel_by_code(db: &Db, code: impl IntArg) -> DbResult<Option<Panels>> {
    let Some(code) = code.as_int() else {
        return Ok(None);
    };
    let mut conn = db.pool().acquire().await?;
    fetch_model::<Panels>(db, &mut conn, "WHERE code = ?", vec![code.into()]).await
}

pub async fn update_panel(db: &Db, code: impl IntArg, kwargs: Vec<(&str, Value)>) -> DbResult<bool> {
    let Some(code) = code.as_int() else {
        tracing::debug!("Panel not found");
        return Ok(false);
    };
    let mut tx = db.pool().begin().await?;
    let tail = format!("WHERE code = ?{}", db::for_update(db.dialect()));
    let Some(panel) = fetch_model::<Panels>(db, &mut tx, &tail, vec![code.into()]).await? else {
        tracing::debug!("Panel not found");
        return Ok(false);
    };
    let resolved = resolve_panel_update_kwargs(Some(&panel), kwargs);
    let set: Vec<(&str, SqlValue)> = resolved
        .iter()
        .filter_map(|(key, value)| {
            Panels::column_kind(key).map(|kind| (key.as_str(), json_to_sql(kind, value)))
        })
        .collect();
    let result = async {
        db::update::<Panels>(db, &mut tx, set, "WHERE code = ?", vec![code.into()]).await?;
        tx.commit().await
    }
    .await;
    match result {
        Ok(()) => Ok(true),
        Err(err) => {
            tracing::error!("Panel update failed: {err}");
            Ok(false)
        }
    }
}

pub async fn delete_panel(db: &Db, code: impl IntArg) -> DbResult<bool> {
    let Some(panel) = get_panel_by_code(db, code).await? else {
        return Ok(false);
    };
    let mut tx = db.pool().begin().await?;
    db::delete::<Panels>(db, &mut tx, "WHERE code = ?", vec![panel.code.into()]).await?;
    db::delete::<PendingConfig>(db, &mut tx, "WHERE panel_code = ?", vec![panel.code.into()]).await?;
    tx.commit().await?;
    let key = format!("panel_locations_{}", panel.code);
    let tail = format!("WHERE {} = ? AND lang = ?", quote(db.dialect(), "key"));
    let removed = async {
        let mut tx = db.pool().begin().await?;
        db::delete::<BotText>(db, &mut tx, &tail, vec![key.into(), "fa".into()]).await?;
        tx.commit().await
    }
    .await;
    let _ = removed;
    Ok(true)
}

pub async fn count_panel_users(db: &Db, panel_code: impl IntArg) -> DbResult<i64> {
    let Some(code) = panel_code.as_int() else {
        return Ok(0);
    };
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(
        db,
        &mut conn,
        "SELECT COUNT(*) FROM services WHERE services.in_panel = ?",
        vec![code.into()],
    )
    .await?
    .unwrap_or(0))
}

pub async fn get_panel_user_counts(db: &Db) -> DbResult<HashMap<i64, i64>> {
    let sql = format!(
        "SELECT services.in_panel, COUNT(*) FROM {} GROUP BY services.in_panel",
        quote(db.dialect(), Service::TABLE)
    );
    let rows = sqlx::query(&sql).fetch_all(db.pool()).await?;
    let mut out = HashMap::new();
    for row in &rows {
        if let Some(panel) = get_opt_i64_at(row, 0)? {
            out.insert(panel, get_opt_i64_at(row, 1)?.unwrap_or(0));
        }
    }
    Ok(out)
}

pub async fn is_panel_at_capacity(db: &Db, panel_code: impl IntArg) -> DbResult<bool> {
    let code = panel_code.as_int();
    let Some(panel) = get_panel_by_code(db, code).await? else {
        return Ok(false);
    };
    let Some(limit) = panel_user_limit(&panel) else {
        return Ok(false);
    };
    let Some(code) = code else {
        return Ok(false);
    };
    Ok(count_panel_users(db, code).await? >= limit)
}

pub async fn get_reseller_panels(db: &Db) -> DbResult<Vec<Panels>> {
    let mut panels = get_all_panels(db).await?;
    panels.retain(|panel| panel.kind().supports_resellers());
    Ok(panels)
}

pub async fn get_available_panels(db: &Db) -> DbResult<Vec<Panels>> {
    let all = get_all_panels(db).await?;
    let counts = get_panel_user_counts(db).await?;
    Ok(all
        .into_iter()
        .filter(panel_shop_sale_enabled)
        .filter(|panel| match panel_user_limit(panel) {
            None => true,
            Some(limit) => counts.get(&panel.code).copied().unwrap_or(0) < limit,
        })
        .collect())
}
