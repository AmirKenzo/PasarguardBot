use pgb_core::i18n::{fa, tr};
use pgb_domain::db::{self, DbResult, json_truthy};
use pgb_domain::models::WebappTheme;
use pgb_domain::pyfmt::{py_round_ndigits, py_slice, py_strip};
use pgb_domain::repo::settings;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::json::{dumps_unicode, file_slug, now_ts};
use super::pack::{PACK_FORMAT, PACK_VERSION, SOURCE_BOT};
use crate::Ctx;
use crate::pyval::py_str;

pub const PALETTE_KEYS: [&str; 12] = [
    "bg",
    "surface",
    "surface_2",
    "text",
    "text_muted",
    "primary",
    "primary_strong",
    "primary_text",
    "accent",
    "success",
    "warning",
    "danger",
];
pub const SCHEMES: [&str; 2] = ["light", "dark"];
const MIN_RADIUS: i64 = 4;
const MAX_RADIUS: i64 = 26;
const DEFAULT_RADIUS: i64 = 16;
const MAX_BORDER_ALPHA: f64 = 0.35;
const MAX_NAME_LENGTH: usize = 100;
pub const MAX_LIBRARY_THEMES: i64 = 50;
const DEFAULT_THEME_NAME: &str = "Theme";
const SHARE_FILE_SUFFIX: &str = ".kenzotheme.json";

pub const MODE_TELEGRAM: &str = "telegram";
pub const MODE_CUSTOM: &str = "custom";
pub const MODES: [&str; 2] = [MODE_TELEGRAM, MODE_CUSTOM];
pub const DEFAULT_ACTIVE: &str = "default";
pub const CUSTOM_PREFIX: &str = "custom:";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ThemeError(pub &'static str);

#[derive(Debug, thiserror::Error)]
pub enum WebappThemeError {
    #[error(transparent)]
    Theme(#[from] ThemeError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

pub fn error_text(code: &str) -> &'static str {
    let key = match code {
        "bad_theme" => "webapp_themes.bad_theme",
        "not_found" => "webapp_themes.not_found",
        "library_full" => "webapp_themes.library_full",
        "bad_active" => "webapp_themes.bad_active",
        "bad_mode" => "webapp_themes.bad_mode",
        _ => "webapp_themes.failed",
    };
    fa(key)
}

pub fn custom_id(theme_id: i64) -> String {
    format!("{CUSTOM_PREFIX}{theme_id}")
}

pub fn parse_custom_id(active: &str) -> Option<i64> {
    let tail = active.strip_prefix(CUSTOM_PREFIX)?;
    if tail.is_empty() || !tail.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    tail.parse().ok()
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..]
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn is_preset_id(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let lower_alnum = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    lower_alnum(first) && value.chars().count() <= 40 && chars.all(|c| lower_alnum(c) || c == '_' || c == '-')
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

fn palette(raw: Option<&Value>, scheme: &str) -> Result<Map<String, Value>, ThemeError> {
    let Some(Value::Object(raw)) = raw else {
        return Err(ThemeError("bad_theme"));
    };
    let mut out = Map::new();
    for key in PALETTE_KEYS {
        let Some(Value::String(text)) = raw.get(key) else {
            return Err(ThemeError("bad_theme"));
        };
        let color = py_strip(text).to_lowercase();
        if !is_hex_color(&color) {
            return Err(ThemeError("bad_theme"));
        }
        out.insert(key.to_string(), Value::String(color));
    }
    let default_alpha = if scheme == "light" { 0.11 } else { 0.12 };
    let alpha = match raw.get("border_alpha") {
        None => default_alpha,
        Some(value) => number(value).ok_or(ThemeError("bad_theme"))?,
    };
    let alpha = py_round_ndigits(alpha.clamp(0.0, MAX_BORDER_ALPHA), 3);
    out.insert("border_alpha".into(), json!(alpha));
    Ok(out)
}

pub fn normalize_theme(raw: &Value) -> Result<Value, ThemeError> {
    let Value::Object(map) = raw else {
        return Err(ThemeError("bad_theme"));
    };
    let radius = match map.get("radius") {
        None => DEFAULT_RADIUS,
        Some(Value::Number(number)) => match number.as_i64() {
            Some(int) => int,
            None => number
                .as_f64()
                .map(|f| f.round_ties_even() as i64)
                .ok_or(ThemeError("bad_theme"))?,
        },
        Some(_) => return Err(ThemeError("bad_theme")),
    };
    let mut theme = Map::new();
    theme.insert("radius".into(), json!(radius.clamp(MIN_RADIUS, MAX_RADIUS)));
    for scheme in SCHEMES {
        theme.insert(
            scheme.to_string(),
            Value::Object(palette(map.get(scheme), scheme)?),
        );
    }
    Ok(Value::Object(theme))
}

#[derive(Debug, Clone, Serialize)]
pub struct ThemeEntry {
    pub id: i64,
    pub name: String,
    pub source_bot: String,
    pub imported: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub theme: Value,
}

fn load(row: &WebappTheme) -> Option<Value> {
    let parsed = serde_json::from_str::<Value>(&row.data)
        .ok()
        .and_then(|raw| normalize_theme(&raw).ok());
    if parsed.is_none() {
        tracing::warn!("webapp theme {} has unreadable data", row.id);
    }
    parsed
}

fn entry(row: WebappTheme, theme: Value) -> ThemeEntry {
    ThemeEntry {
        id: row.id,
        name: row.name,
        source_bot: row.source_bot.unwrap_or_default(),
        imported: row.imported,
        created_at: row.created_at,
        updated_at: row.updated_at,
        theme,
    }
}

async fn fetch_row(ctx: &Ctx, theme_id: i64) -> DbResult<Option<WebappTheme>> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    db::fetch_model::<WebappTheme>(db, &mut conn, "WHERE id = ?", vec![theme_id.into()]).await
}

pub async fn list_themes(ctx: &Ctx) -> DbResult<Vec<ThemeEntry>> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    let rows = db::fetch_models::<WebappTheme>(db, &mut conn, "ORDER BY created_at", vec![]).await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| load(&row).map(|theme| entry(row, theme)))
        .collect())
}

pub async fn get_theme(ctx: &Ctx, theme_id: i64) -> DbResult<Option<ThemeEntry>> {
    let Some(row) = fetch_row(ctx, theme_id).await? else {
        return Ok(None);
    };
    Ok(load(&row).map(|theme| entry(row, theme)))
}

pub async fn save_theme(
    ctx: &Ctx,
    raw: &Value,
    name: &str,
    theme_id: Option<i64>,
    actor_id: Option<i64>,
    source_bot: &str,
    imported: bool,
) -> Result<i64, WebappThemeError> {
    let theme = normalize_theme(raw)?;
    let clean_name = py_slice(py_strip(name), MAX_NAME_LENGTH).to_string();
    let clean_name = if clean_name.is_empty() {
        DEFAULT_THEME_NAME.to_string()
    } else {
        clean_name
    };
    let now = now_ts();
    let data = dumps_unicode(&theme);
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let saved_id = match theme_id {
        None => {
            let count = db::fetch_int(db, &mut tx, "SELECT COUNT(id) FROM webapp_themes", vec![])
                .await?
                .unwrap_or(0);
            if count >= MAX_LIBRARY_THEMES {
                return Err(ThemeError("library_full").into());
            }
            let source = py_slice(py_strip(source_bot), 40).to_string();
            let id = db::insert::<WebappTheme>(
                db,
                &mut tx,
                vec![
                    ("name", clean_name.into()),
                    ("data", data.into()),
                    ("source_bot", (!source.is_empty()).then_some(source).into()),
                    ("imported", imported.into()),
                    ("created_by", actor_id.into()),
                    ("created_at", now.into()),
                    ("updated_at", now.into()),
                ],
            )
            .await?;
            id.ok_or_else(|| sqlx::Error::Protocol("insert returned no id".into()))?
        }
        Some(theme_id) => {
            let updated = db::update::<WebappTheme>(
                db,
                &mut tx,
                vec![
                    ("name", clean_name.into()),
                    ("data", data.into()),
                    ("updated_at", now.into()),
                ],
                "WHERE id = ?",
                vec![theme_id.into()],
            )
            .await?;
            if updated == 0
                && db::fetch_model::<WebappTheme>(db, &mut tx, "WHERE id = ?", vec![theme_id.into()])
                    .await?
                    .is_none()
            {
                return Err(ThemeError("not_found").into());
            }
            theme_id
        }
    };
    tx.commit().await?;

    let config = get_config(ctx).await;
    if config.active == custom_id(saved_id) {
        write(ctx, vec![("webapp_theme_snapshot", theme)]).await;
    }
    Ok(saved_id)
}

pub async fn delete_theme(ctx: &Ctx, theme_id: i64) -> DbResult<bool> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let deleted = db::delete::<WebappTheme>(db, &mut tx, "WHERE id = ?", vec![theme_id.into()]).await?;
    tx.commit().await?;
    if deleted == 0 {
        return Ok(false);
    }
    let config = get_config(ctx).await;
    if config.active == custom_id(theme_id) {
        write(
            ctx,
            vec![
                ("webapp_theme_active", json!(DEFAULT_ACTIVE)),
                ("webapp_theme_snapshot", Value::Null),
            ],
        )
        .await;
    }
    Ok(true)
}

pub async fn write_settings(ctx: &Ctx, updates: &[(&str, Value)]) {
    let db = &ctx.app.db;
    match settings::get_settings(db).await {
        Some(current) => {
            settings::update_setting(db, current.id, updates).await;
        }
        None => {
            settings::add_setting(db, updates).await;
        }
    }
}

async fn write(ctx: &Ctx, mut updates: Vec<(&str, Value)>) {
    let version = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    updates.push(("webapp_theme_version", json!(version)));
    write_settings(ctx, &updates).await;
}

#[derive(Debug, Clone)]
pub struct ThemeConfig {
    pub mode: String,
    pub active: String,
    pub snapshot: Option<Value>,
    pub user_scheme: bool,
    pub user_pick: bool,
    pub version: i64,
}

pub async fn get_config(ctx: &Ctx) -> ThemeConfig {
    let setting = settings::get_settings(&ctx.app.db).await;
    let read = |key: &str| -> Option<Value> {
        setting
            .as_ref()
            .and_then(|s| s.get(key))
            .filter(|value| !value.is_null())
    };
    let mode = match read("webapp_theme_mode") {
        Some(Value::String(mode)) if MODES.contains(&mode.as_str()) => mode,
        _ => MODE_TELEGRAM.to_string(),
    };
    let active = read("webapp_theme_active")
        .filter(json_truthy)
        .map_or_else(|| DEFAULT_ACTIVE.to_string(), |value| py_str(&value));
    let snapshot = read("webapp_theme_snapshot").and_then(|raw| normalize_theme(&raw).ok());
    let version = read("webapp_theme_version")
        .and_then(|value| crate::pyval::py_int(Some(&value)))
        .unwrap_or(0);
    ThemeConfig {
        mode,
        active,
        snapshot,
        user_scheme: read("webapp_theme_user_scheme").is_none_or(|v| json_truthy(&v)),
        user_pick: read("webapp_theme_user_pick").is_some_and(|v| json_truthy(&v)),
        version,
    }
}

pub async fn update_options(
    ctx: &Ctx,
    mode: Option<&str>,
    user_scheme: Option<bool>,
    user_pick: Option<bool>,
) -> Result<(), ThemeError> {
    let mut updates: Vec<(&str, Value)> = Vec::new();
    if let Some(mode) = mode {
        if !MODES.contains(&mode) {
            return Err(ThemeError("bad_mode"));
        }
        updates.push(("webapp_theme_mode", json!(mode)));
    }
    if let Some(flag) = user_scheme {
        updates.push(("webapp_theme_user_scheme", json!(flag)));
    }
    if let Some(flag) = user_pick {
        updates.push(("webapp_theme_user_pick", json!(flag)));
    }
    if !updates.is_empty() {
        write(ctx, updates).await;
    }
    Ok(())
}

pub async fn activate(ctx: &Ctx, active: &str, snapshot: Option<&Value>) -> Result<Value, WebappThemeError> {
    let theme = match parse_custom_id(active) {
        Some(theme_id) => {
            get_theme(ctx, theme_id)
                .await?
                .ok_or(ThemeError("not_found"))?
                .theme
        }
        None if active.starts_with(CUSTOM_PREFIX) || !is_preset_id(active) => {
            return Err(ThemeError("bad_active").into());
        }
        None => normalize_theme(snapshot.unwrap_or(&Value::Null))?,
    };
    write(
        ctx,
        vec![
            ("webapp_theme_mode", json!(MODE_CUSTOM)),
            ("webapp_theme_active", json!(active)),
            ("webapp_theme_snapshot", theme.clone()),
        ],
    )
    .await;
    Ok(theme)
}

#[derive(Debug, Clone, Serialize)]
pub struct ThemeChoice {
    pub id: String,
    pub name: String,
    pub theme: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicConfig {
    pub mode: String,
    pub active: String,
    pub theme: Option<Value>,
    pub user_scheme: bool,
    pub user_pick: bool,
    pub version: i64,
    pub choices: Vec<ThemeChoice>,
}

pub async fn public_config(ctx: &Ctx) -> DbResult<PublicConfig> {
    let config = get_config(ctx).await;
    let choices = if config.user_pick {
        list_themes(ctx)
            .await?
            .into_iter()
            .map(|entry| ThemeChoice {
                id: custom_id(entry.id),
                name: entry.name,
                theme: entry.theme,
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(PublicConfig {
        mode: config.mode,
        active: config.active,
        theme: config.snapshot,
        user_scheme: config.user_scheme,
        user_pick: config.user_pick,
        version: config.version,
        choices,
    })
}

pub fn share_pack(entry: &ThemeEntry) -> Value {
    json!({
        "format": PACK_FORMAT,
        "version": PACK_VERSION,
        "name": entry.name,
        "source": {
            "bot": SOURCE_BOT,
            "app_version": pgb_core::APP_VERSION,
            "created_at": now_ts(),
        },
        "webapp": entry.theme,
    })
}

pub fn share_file_name(name: &str) -> String {
    let slug = file_slug(name);
    let slug = if slug.is_empty() {
        "webapp-theme".to_string()
    } else {
        slug
    };
    format!("{slug}{SHARE_FILE_SUFFIX}")
}

pub fn share_caption(entry: &ThemeEntry) -> String {
    tr("webapp_themes.share_caption", &[("name", &entry.name)])
}
