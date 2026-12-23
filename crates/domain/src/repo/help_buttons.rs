use std::collections::{HashMap, HashSet};

use pgb_core::Db;
use pgb_core::encoding::py_json_dumps;
use serde_json::Value;
use sqlx::AnyConnection;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models, get_i64};
use crate::models::HelpButton;

fn py_strip(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

fn strip_or_none(value: &str) -> Option<String> {
    let stripped = py_strip(value);
    (!stripped.is_empty()).then(|| stripped.to_string())
}

fn normalize_callback_key(value: &str) -> String {
    py_strip(value).to_lowercase().replace(' ', "_")
}

fn explicit_json(value: Option<&Value>) -> SqlValue {
    SqlValue::Text(Some(match value {
        Some(value) => py_json_dumps(value),
        None => "null".to_string(),
    }))
}

async fn max_column(db: &Db, conn: &mut AnyConnection, column: &str) -> DbResult<Option<i64>> {
    db::fetch_int(
        db,
        conn,
        &format!("SELECT MAX({column}) FROM help_buttons"),
        vec![],
    )
    .await
}

async fn set_number(conn: &mut AnyConnection, db: &Db, id: i64, number: i64) -> DbResult<()> {
    db::update::<HelpButton>(
        db,
        conn,
        vec![("button_number", number.into())],
        "WHERE id = ?",
        vec![id.into()],
    )
    .await?;
    Ok(())
}

pub async fn get_button(db: &Db, button_number: i64) -> Option<HelpButton> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<HelpButton>(
            db,
            &mut conn,
            "WHERE button_number = ?",
            vec![button_number.into()],
        )
        .await
    }
    .await;
    result.ok().flatten()
}

pub async fn get_by_id(db: &Db, button_id: i64) -> Option<HelpButton> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<HelpButton>(db, &mut conn, "WHERE id = ?", vec![button_id.into()]).await
    }
    .await;
    result.ok().flatten()
}

pub async fn set_button_number(db: &Db, button_id: i64, new_number: i64) -> bool {
    if new_number < 1 {
        return false;
    }
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        let Some(button) =
            fetch_model::<HelpButton>(db, &mut tx, "WHERE id = ?", vec![button_id.into()]).await?
        else {
            return Ok(false);
        };
        let old_number = button.button_number;
        if old_number == new_number {
            tx.commit().await?;
            return Ok(true);
        }
        let other =
            fetch_model::<HelpButton>(db, &mut tx, "WHERE button_number = ?", vec![new_number.into()])
                .await?;
        match other {
            Some(other) => {
                let temp = max_column(db, &mut tx, "button_number").await?.unwrap_or(0) + 1;
                set_number(&mut tx, db, button.id, temp).await?;
                let mut pending = [(button.id, new_number), (other.id, old_number)];
                pending.sort_by_key(|(id, _)| *id);
                for (id, number) in pending {
                    set_number(&mut tx, db, id, number).await?;
                }
            }
            None => set_number(&mut tx, db, button.id, new_number).await?,
        }
        tx.commit().await?;
        Ok(true)
    }
    .await;
    result.unwrap_or(false)
}

pub async fn set_button(
    db: &Db,
    button_number: i64,
    button_text: Option<&str>,
    button_url: Option<&str>,
    button_style: Option<&str>,
    button_icon: Option<i64>,
    clear_icon: bool,
) -> bool {
    let result: DbResult<()> = async {
        let mut tx = db.pool().begin().await?;
        let existing =
            fetch_model::<HelpButton>(db, &mut tx, "WHERE button_number = ?", vec![button_number.into()])
                .await?;
        if let Some(existing) = existing {
            let mut set: Vec<(&str, SqlValue)> = Vec::new();
            if let Some(text) = button_text {
                set.push(("button_text", text.into()));
            }
            if let Some(url) = button_url {
                set.push(("button_url", url.into()));
            }
            if let Some(style) = button_style {
                set.push(("button_style", (!style.is_empty()).then_some(style).into()));
            }
            if clear_icon || button_icon.is_some() {
                set.push((
                    "button_icon",
                    (if clear_icon { None } else { button_icon }).into(),
                ));
            }
            db::update::<HelpButton>(db, &mut tx, set, "WHERE id = ?", vec![existing.id.into()]).await?;
        } else {
            db::insert::<HelpButton>(
                db,
                &mut tx,
                vec![
                    ("button_number", button_number.into()),
                    ("button_text", button_text.into()),
                    ("button_url", button_url.into()),
                    ("button_style", button_style.into()),
                    ("button_icon", button_icon.into()),
                ],
            )
            .await?;
        }
        tx.commit().await
    }
    .await;
    result.is_ok()
}

pub async fn apply_layout(db: &Db, rows: &[Vec<i64>]) -> bool {
    let result: DbResult<()> = async {
        let mut tx = db.pool().begin().await?;
        let buttons = fetch_models::<HelpButton>(db, &mut tx, "ORDER BY button_number", vec![]).await?;
        let by_id: HashMap<i64, &HelpButton> = buttons.iter().map(|b| (b.id, b)).collect();
        let mut placed: HashSet<i64> = HashSet::new();
        let mut ordered_rows: Vec<Vec<i64>> = Vec::new();
        for row in rows {
            let row_ids: Vec<i64> = row
                .iter()
                .copied()
                .filter(|id| by_id.contains_key(id) && !placed.contains(id))
                .collect();
            if row_ids.is_empty() {
                continue;
            }
            placed.extend(row_ids.iter().copied());
            ordered_rows.push(row_ids);
        }
        for button in &buttons {
            if !placed.contains(&button.id) {
                ordered_rows.push(vec![button.id]);
            }
        }

        let mut by_pk: Vec<&HelpButton> = buttons.iter().collect();
        by_pk.sort_by_key(|b| b.id);
        for button in &by_pk {
            if button.button_number != -button.id {
                set_number(&mut tx, db, button.id, -button.id).await?;
            }
        }

        let mut targets: Vec<(i64, i64)> = Vec::new();
        let mut number = 1;
        for row in &ordered_rows {
            for id in row {
                targets.push((*id, number));
                number += 1;
            }
            number += 1;
        }
        targets.sort_by_key(|(id, _)| *id);
        for (id, number) in targets {
            if number != -id {
                set_number(&mut tx, db, id, number).await?;
            }
        }
        tx.commit().await
    }
    .await;
    result.is_ok()
}

pub async fn next_row_number(db: &Db) -> i64 {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        max_column(db, &mut conn, "button_number").await
    }
    .await;
    match result {
        Ok(Some(max)) if max != 0 => max + 2,
        _ => 1,
    }
}

pub async fn get_all_buttons(db: &Db) -> Vec<HelpButton> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<HelpButton>(db, &mut conn, "ORDER BY button_number", vec![]).await
    }
    .await;
    result.unwrap_or_default()
}

pub async fn delete_button(db: &Db, button_number: i64) -> bool {
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        let deleted =
            db::delete::<HelpButton>(db, &mut tx, "WHERE button_number = ?", vec![button_number.into()])
                .await?;
        tx.commit().await?;
        Ok(deleted > 0)
    }
    .await;
    result.unwrap_or(false)
}

pub async fn initialize_default_buttons(db: &Db) {
    let _ = async {
        let mut tx = db.pool().begin().await?;
        let sql =
            db.sql("SELECT button_number FROM help_buttons WHERE button_number IN (1, 2, 3, 4, 5, 6, 7, 8)");
        let rows = sqlx::query(&sql).fetch_all(&mut *tx).await?;
        let existing: HashSet<i64> = rows
            .iter()
            .map(|row| get_i64(row, "button_number"))
            .collect::<DbResult<_>>()?;
        let mut added = false;
        for number in 1..=8i64 {
            if existing.contains(&number) {
                continue;
            }
            db::insert::<HelpButton>(
                db,
                &mut tx,
                vec![
                    ("button_number", number.into()),
                    ("button_text", SqlValue::null_text()),
                    ("button_url", SqlValue::null_text()),
                ],
            )
            .await?;
            added = true;
        }
        if added {
            tx.commit().await?;
        }
        DbResult::Ok(())
    }
    .await;
}

pub async fn download_app_get_all(db: &Db, order_by_number: bool) -> Vec<HelpButton> {
    let tail = if order_by_number {
        "WHERE callback_key IS NOT NULL ORDER BY button_number ASC, id ASC"
    } else {
        "WHERE callback_key IS NOT NULL"
    };
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<HelpButton>(db, &mut conn, tail, vec![]).await
    }
    .await;
    result.unwrap_or_default()
}

pub async fn download_app_get_by_id(db: &Db, app_id: i64) -> Option<HelpButton> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<HelpButton>(
            db,
            &mut conn,
            "WHERE id = ? AND callback_key IS NOT NULL",
            vec![app_id.into()],
        )
        .await
    }
    .await;
    result.ok().flatten()
}

pub async fn download_app_get_by_callback_key(db: &Db, callback_key: &str) -> Option<HelpButton> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<HelpButton>(db, &mut conn, "WHERE callback_key = ?", vec![callback_key.into()]).await
    }
    .await;
    result.ok().flatten()
}

async fn insert_download_row(
    db: &Db,
    values: impl FnOnce(i64, i64) -> Vec<(&'static str, SqlValue)>,
) -> DbResult<Option<HelpButton>> {
    let mut tx = db.pool().begin().await?;
    let next_number = max_column(db, &mut tx, "button_number").await?.unwrap_or(0) + 1;
    let next_id = max_column(db, &mut tx, "id").await?.unwrap_or(0) + 1;
    db::insert::<HelpButton>(db, &mut tx, values(next_id, next_number)).await?;
    let button = fetch_model::<HelpButton>(db, &mut tx, "WHERE id = ?", vec![next_id.into()]).await?;
    tx.commit().await?;
    Ok(button)
}

#[allow(clippy::too_many_arguments)]
pub async fn download_app_create(
    db: &Db,
    button_text: &str,
    callback_key: &str,
    repo_owner: &str,
    repo_name: &str,
    categories: &Value,
    default_file: Option<&str>,
    ios_url: Option<&str>,
    download_targets: Option<&Value>,
) -> Option<HelpButton> {
    let callback_key = normalize_callback_key(callback_key);
    let result = insert_download_row(db, |id, number| {
        vec![
            ("id", id.into()),
            ("button_number", number.into()),
            ("button_text", py_strip(button_text).into()),
            ("button_url", SqlValue::null_text()),
            ("callback_key", callback_key.into()),
            ("repo_owner", py_strip(repo_owner).into()),
            ("repo_name", py_strip(repo_name).into()),
            ("categories", explicit_json(Some(categories))),
            ("download_targets", explicit_json(download_targets)),
            (
                "default_file",
                default_file.filter(|v| !v.is_empty()).map(py_strip).into(),
            ),
            ("ios_url", ios_url.filter(|v| !v.is_empty()).map(py_strip).into()),
        ]
    })
    .await;
    result.ok().flatten()
}

pub async fn download_app_create_text_only(
    db: &Db,
    button_text: &str,
    callback_key: &str,
    custom_message: &str,
) -> Option<HelpButton> {
    let callback_key = normalize_callback_key(callback_key);
    let result = insert_download_row(db, |id, number| {
        vec![
            ("id", id.into()),
            ("button_number", number.into()),
            ("button_text", py_strip(button_text).into()),
            ("button_url", SqlValue::null_text()),
            ("callback_key", callback_key.into()),
            ("repo_owner", SqlValue::null_text()),
            ("repo_name", SqlValue::null_text()),
            ("categories", explicit_json(None)),
            ("default_file", SqlValue::null_text()),
            ("ios_url", SqlValue::null_text()),
            ("custom_message", strip_or_none(custom_message).into()),
        ]
    })
    .await;
    result.ok().flatten()
}

#[derive(Debug, Clone, Default)]
pub struct DownloadAppUpdate<'a> {
    pub button_text: Option<&'a str>,
    pub callback_key: Option<&'a str>,
    pub repo_owner: Option<&'a str>,
    pub repo_name: Option<&'a str>,
    pub categories: Option<&'a Value>,
    pub download_targets: Option<&'a Value>,
    pub default_file: Option<&'a str>,
    pub ios_url: Option<&'a str>,
    pub custom_message: Option<&'a str>,
    pub button_style: Option<&'a str>,
    pub button_icon: Option<i64>,
    pub clear_icon: bool,
}

pub async fn download_app_update(db: &Db, app_id: i64, fields: DownloadAppUpdate<'_>) -> bool {
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        if fetch_model::<HelpButton>(
            db,
            &mut tx,
            "WHERE id = ? AND callback_key IS NOT NULL",
            vec![app_id.into()],
        )
        .await?
        .is_none()
        {
            return Ok(false);
        }
        let mut set: Vec<(&str, SqlValue)> = Vec::new();
        if let Some(v) = fields.button_text {
            set.push(("button_text", py_strip(v).into()));
        }
        if let Some(v) = fields.callback_key {
            set.push(("callback_key", normalize_callback_key(v).into()));
        }
        if let Some(v) = fields.repo_owner {
            set.push(("repo_owner", py_strip(v).into()));
        }
        if let Some(v) = fields.repo_name {
            set.push(("repo_name", py_strip(v).into()));
        }
        if let Some(v) = fields.categories {
            set.push(("categories", SqlValue::json(v)));
        }
        if let Some(v) = fields.download_targets {
            set.push(("download_targets", SqlValue::json(v)));
        }
        if let Some(v) = fields.default_file {
            set.push(("default_file", strip_or_none(v).into()));
        }
        if let Some(v) = fields.ios_url {
            set.push(("ios_url", strip_or_none(v).into()));
        }
        if let Some(v) = fields.custom_message {
            set.push(("custom_message", strip_or_none(v).into()));
        }
        if let Some(v) = fields.button_style {
            set.push(("button_style", strip_or_none(v).into()));
        }
        if fields.clear_icon || fields.button_icon.is_some() {
            let icon = if fields.clear_icon {
                None
            } else {
                fields.button_icon
            };
            set.push(("button_icon", icon.into()));
        }
        db::update::<HelpButton>(db, &mut tx, set, "WHERE id = ?", vec![app_id.into()]).await?;
        tx.commit().await?;
        Ok(true)
    }
    .await;
    result.unwrap_or(false)
}

pub async fn download_app_delete(db: &Db, app_id: i64) -> bool {
    let result: DbResult<bool> = async {
        let mut tx = db.pool().begin().await?;
        let deleted = db::delete::<HelpButton>(
            db,
            &mut tx,
            "WHERE id = ? AND callback_key IS NOT NULL",
            vec![app_id.into()],
        )
        .await?;
        tx.commit().await?;
        Ok(deleted > 0)
    }
    .await;
    result.unwrap_or(false)
}
