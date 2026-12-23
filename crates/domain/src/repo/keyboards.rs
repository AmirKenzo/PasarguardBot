use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use pgb_core::Db;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, current_language, languages};
use tokio::sync::Mutex;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models};
use crate::models::KeyboardButton;
use crate::texts::{glass_text, is_glass_text, keyboard_button_default, unglass_text};

#[derive(Debug, Default)]
pub struct ButtonCache {
    rows: Vec<KeyboardButton>,
    by_key: HashMap<String, usize>,
}

impl ButtonCache {
    fn new(rows: Vec<KeyboardButton>) -> Self {
        let by_key = rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.button_key.clone(), index))
            .collect();
        Self { rows, by_key }
    }

    pub fn get(&self, key: &str) -> Option<&KeyboardButton> {
        self.by_key.get(key).map(|index| &self.rows[*index])
    }

    pub fn rows(&self) -> &[KeyboardButton] {
        &self.rows
    }

    pub fn label(&self, key: &str, lang: &str) -> Option<&str> {
        if lang == DEFAULT_LANGUAGE {
            return None;
        }
        self.get(key)?
            .button_text_en
            .as_deref()
            .filter(|label| !label.is_empty())
    }

    pub fn text(&self, key: &str, lang: &str) -> Option<String> {
        let base = self
            .get(key)
            .map(|row| row.button_text.as_str())
            .filter(|text| !text.is_empty());
        if lang == DEFAULT_LANGUAGE {
            return base.map(str::to_string);
        }
        let own = self
            .label(key, lang)
            .map(str::to_string)
            .or_else(|| keyboard_button_default(I18n::global(), key, lang));
        match own {
            // The glassy look belongs to the button, not to one language.
            Some(text) if base.is_some_and(is_glass_text) => Some(glass_text(&text)),
            Some(text) => Some(text),
            None => base.map(str::to_string),
        }
    }
}

fn cache() -> &'static Mutex<Option<Arc<ButtonCache>>> {
    static CACHE: OnceLock<Mutex<Option<Arc<ButtonCache>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

pub async fn invalidate_keyboard_button_cache() {
    *cache().lock().await = None;
}

async fn load_buttons(db: &Db) -> DbResult<Vec<KeyboardButton>> {
    let mut conn = db.pool().acquire().await?;
    fetch_models::<KeyboardButton>(db, &mut conn, "", vec![]).await
}

pub async fn button_cache(db: &Db) -> Arc<ButtonCache> {
    let mut guard = cache().lock().await;
    if let Some(cached) = guard.as_ref() {
        return cached.clone();
    }
    let rows = load_buttons(db).await.unwrap_or_default();
    let loaded = Arc::new(ButtonCache::new(rows));
    *guard = Some(loaded.clone());
    loaded
}

pub async fn get_button(db: &Db, button_key: &str) -> Option<KeyboardButton> {
    button_cache(db).await.get(button_key).cloned()
}

pub async fn set_button_label(db: &Db, button_key: &str, lang: &str, label: &str) -> bool {
    if lang == DEFAULT_LANGUAGE {
        return set_button_text(db, button_key, label, None).await;
    }
    save_button(
        db,
        button_key,
        ButtonUpdate::default(),
        Some(&unglass_text(label)),
    )
    .await
}

/// In any language: a keyboard sent before the user switched languages stays on the screen.
pub async fn is_button_text(db: &Db, button_key: &str, default: &str, text: &str) -> bool {
    let text = unglass_text(text);
    if text == default {
        return true;
    }
    let cache = button_cache(db).await;
    languages().iter().any(|language| {
        cache
            .text(button_key, language.code)
            .is_some_and(|label| unglass_text(&label) == text)
            || keyboard_button_default(I18n::global(), button_key, language.code)
                .is_some_and(|label| label == text)
    })
}

#[derive(Debug, Clone, Default)]
pub struct ButtonUpdate<'a> {
    pub button_text: Option<&'a str>,
    pub description: Option<&'a str>,
    pub button_style: Option<&'a str>,
    pub button_icon: Option<i64>,
    pub clear_icon: bool,
}

pub async fn set_button(db: &Db, button_key: &str, update: ButtonUpdate<'_>) -> bool {
    save_button(db, button_key, update, None).await
}

async fn save_button(
    db: &Db,
    button_key: &str,
    update: ButtonUpdate<'_>,
    button_text_en: Option<&str>,
) -> bool {
    let english = button_text_en.map(|text| (!text.is_empty()).then_some(text));
    let result: DbResult<()> = async {
        let mut tx = db.pool().begin().await?;
        let existing =
            fetch_model::<KeyboardButton>(db, &mut tx, "WHERE button_key = ?", vec![button_key.into()])
                .await?;
        let style = update.button_style.map(|style| style.trim().to_string());
        match existing {
            Some(row) => {
                let mut set = Vec::new();
                if let Some(text) = update.button_text {
                    set.push(("button_text", SqlValue::from(text)));
                }
                if let Some(english) = english {
                    set.push(("button_text_en", english.into()));
                }
                if let Some(description) = update.description {
                    set.push(("description", description.into()));
                }
                if let Some(style) = style {
                    set.push(("button_style", style.into()));
                }
                if update.clear_icon || update.button_icon.is_some() {
                    let icon = if update.clear_icon {
                        None
                    } else {
                        update.button_icon
                    };
                    set.push(("button_icon", icon.into()));
                }
                db::update::<KeyboardButton>(db, &mut tx, set, "WHERE id = ?", vec![row.id.into()]).await?;
            }
            None => {
                // button_text is NOT NULL; "" is read as "unset" everywhere.
                db::insert::<KeyboardButton>(
                    db,
                    &mut tx,
                    vec![
                        ("button_key", button_key.into()),
                        ("button_text", update.button_text.unwrap_or("").into()),
                        ("button_text_en", english.flatten().into()),
                        ("description", update.description.into()),
                        ("button_style", style.into()),
                        ("button_icon", update.button_icon.into()),
                        ("hidden", false.into()),
                    ],
                )
                .await?;
            }
        }
        tx.commit().await
    }
    .await;
    if result.is_err() {
        return false;
    }
    invalidate_keyboard_button_cache().await;
    true
}

pub async fn set_button_text(
    db: &Db,
    button_key: &str,
    button_text: &str,
    description: Option<&str>,
) -> bool {
    set_button(
        db,
        button_key,
        ButtonUpdate {
            button_text: Some(button_text),
            description,
            ..ButtonUpdate::default()
        },
    )
    .await
}

pub async fn get_all(db: &Db) -> Vec<KeyboardButton> {
    button_cache(db).await.rows().to_vec()
}

pub async fn get_home_layout(db: &Db) -> Vec<(String, (i64, i64))> {
    button_cache(db)
        .await
        .rows()
        .iter()
        .filter_map(|button| {
            button
                .sort_row
                .map(|row| (button.button_key.clone(), (row, button.sort_order.unwrap_or(0))))
        })
        .collect()
}

pub async fn get_hidden_keys(db: &Db) -> HashSet<String> {
    button_cache(db)
        .await
        .rows()
        .iter()
        .filter(|button| button.hidden)
        .map(|button| button.button_key.clone())
        .collect()
}

pub async fn set_home_layout(db: &Db, layout: &[(String, (i64, i64))], hidden: &HashSet<String>) -> bool {
    let result: DbResult<()> = async {
        let mut tx = db.pool().begin().await?;
        let rows = fetch_models::<KeyboardButton>(db, &mut tx, "", vec![]).await?;
        let placement = |key: &str| {
            layout
                .iter()
                .find(|(layout_key, _)| layout_key == key)
                .map(|(_, place)| *place)
        };
        let existing: HashSet<&str> = rows.iter().map(|row| row.button_key.as_str()).collect();
        for row in &rows {
            let place = placement(&row.button_key);
            let sort_row = place.map(|(r, _)| r);
            let sort_order = place.map(|(_, o)| o);
            let new_hidden = if place.is_some() {
                hidden.contains(&row.button_key)
            } else {
                row.hidden
            };
            if sort_row == row.sort_row && sort_order == row.sort_order && new_hidden == row.hidden {
                continue;
            }
            db::update::<KeyboardButton>(
                db,
                &mut tx,
                vec![
                    ("sort_row", sort_row.into()),
                    ("sort_order", sort_order.into()),
                    ("hidden", new_hidden.into()),
                ],
                "WHERE id = ?",
                vec![row.id.into()],
            )
            .await?;
        }
        for (key, (row_index, order)) in layout {
            if existing.contains(key.as_str()) {
                continue;
            }
            db::insert::<KeyboardButton>(
                db,
                &mut tx,
                vec![
                    ("button_key", key.as_str().into()),
                    ("button_text", "".into()),
                    ("sort_row", (*row_index).into()),
                    ("sort_order", (*order).into()),
                    ("hidden", hidden.contains(key).into()),
                ],
            )
            .await?;
        }
        tx.commit().await
    }
    .await;
    if result.is_err() {
        return false;
    }
    invalidate_keyboard_button_cache().await;
    true
}

pub async fn reset_home_layout(db: &Db) -> bool {
    let result: DbResult<()> = async {
        let mut tx = db.pool().begin().await?;
        db::update::<KeyboardButton>(
            db,
            &mut tx,
            vec![
                ("sort_row", SqlValue::null_int()),
                ("sort_order", SqlValue::null_int()),
                ("hidden", false.into()),
            ],
            "",
            vec![],
        )
        .await?;
        tx.commit().await
    }
    .await;
    if result.is_err() {
        return false;
    }
    invalidate_keyboard_button_cache().await;
    true
}

pub async fn get_buttons_by_key_prefix(db: &Db, prefix: &str) -> Vec<KeyboardButton> {
    button_cache(db)
        .await
        .rows()
        .iter()
        .filter(|button| button.button_key.starts_with(prefix))
        .cloned()
        .collect()
}

pub async fn delete_button(db: &Db, button_key: &str) -> bool {
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        let deleted =
            db::delete::<KeyboardButton>(db, &mut tx, "WHERE button_key = ?", vec![button_key.into()])
                .await?;
        tx.commit().await?;
        Ok(deleted > 0)
    }
    .await;
    match result {
        Ok(true) => {
            invalidate_keyboard_button_cache().await;
            true
        }
        _ => false,
    }
}

const DEFAULT_BUTTONS_JSON: &str = include_str!("../../data/default_keyboard_buttons.json");

pub fn default_buttons() -> Vec<(String, String, String)> {
    serde_json::from_str(DEFAULT_BUTTONS_JSON).unwrap_or_default()
}

pub async fn initialize_default_buttons(db: &Db) {
    let _ = async {
        let mut tx = db.pool().begin().await?;
        let rows = sqlx::query("SELECT button_key FROM keyboard_buttons")
            .fetch_all(&mut *tx)
            .await?;
        let mut existing = HashSet::new();
        for row in &rows {
            existing.insert(db::get_string(row, "button_key")?);
        }
        let missing: Vec<_> = default_buttons()
            .into_iter()
            .filter(|(key, _, _)| !existing.contains(key))
            .collect();
        if missing.is_empty() {
            return Ok::<(), sqlx::Error>(());
        }
        for (key, text, description) in missing {
            db::insert::<KeyboardButton>(
                db,
                &mut tx,
                vec![
                    ("button_key", key.into()),
                    ("button_text", text.into()),
                    ("description", description.into()),
                    ("hidden", false.into()),
                ],
            )
            .await?;
        }
        tx.commit().await
    }
    .await;
    invalidate_keyboard_button_cache().await;
}

pub async fn get_button_text(db: &Db, button_key: &str, default: Option<&str>) -> String {
    button_cache(db)
        .await
        .text(button_key, current_language())
        .unwrap_or_else(|| default.unwrap_or(button_key).to_string())
}
