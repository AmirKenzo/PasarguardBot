use pgb_core::Db;
use pgb_core::i18n::DEFAULT_LANGUAGE;

use crate::db::{self, DbResult, SqlValue, fetch_model, fetch_models, is_integrity_error, quote};
use crate::models::BotText;

pub fn panel_locations_text_key(panel_code: i64) -> String {
    format!("panel_locations_{panel_code}")
}

pub fn resolve_text_lang(lang: Option<&str>) -> String {
    let code: String = lang
        .unwrap_or("")
        .trim()
        .to_lowercase()
        .chars()
        .take(10)
        .collect();
    if code.is_empty() {
        DEFAULT_LANGUAGE.to_string()
    } else {
        code
    }
}

fn by_key(db: &Db, key: &str, lang: Option<&str>) -> (String, Vec<SqlValue>) {
    (
        format!("WHERE {} = ? AND lang = ?", quote(db.dialect(), "key")),
        vec![key.into(), resolve_text_lang(lang).into()],
    )
}

async fn find(db: &Db, key: &str, lang: Option<&str>) -> DbResult<Option<BotText>> {
    let (tail, binds) = by_key(db, key, lang);
    let mut conn = db.pool().acquire().await?;
    fetch_model::<BotText>(db, &mut conn, &tail, binds).await
}

pub async fn get_text(db: &Db, key: &str, lang: Option<&str>) -> Option<String> {
    find(db, key, lang).await.ok().flatten().map(|row| row.value)
}

pub async fn get_bot_text(db: &Db, key: &str, lang: Option<&str>) -> Option<BotText> {
    find(db, key, lang).await.ok().flatten()
}

async fn set_text_once(
    db: &Db,
    key: &str,
    value: &str,
    lang: Option<&str>,
    banner_url: Option<&str>,
    banner_position: Option<&str>,
) -> DbResult<()> {
    let (tail, binds) = by_key(db, key, lang);
    let mut tx = db.pool().begin().await?;
    let existing = fetch_model::<BotText>(db, &mut tx, &tail, binds).await?;
    match existing {
        Some(row) => {
            let mut set = vec![("value", SqlValue::from(value))];
            if let Some(url) = banner_url {
                set.push(("banner_url", url.into()));
            }
            if let Some(position) = banner_position {
                set.push(("banner_position", position.into()));
            }
            db::update::<BotText>(db, &mut tx, set, "WHERE id = ?", vec![row.id.into()]).await?;
        }
        None => {
            db::insert::<BotText>(
                db,
                &mut tx,
                vec![
                    ("key", key.into()),
                    ("value", value.into()),
                    ("lang", resolve_text_lang(lang).into()),
                    ("banner_url", banner_url.into()),
                    ("banner_position", banner_position.into()),
                ],
            )
            .await?;
        }
    }
    tx.commit().await
}

pub async fn set_text(
    db: &Db,
    key: &str,
    value: &str,
    lang: Option<&str>,
    banner_url: Option<&str>,
    banner_position: Option<&str>,
) -> bool {
    for _ in 0..2 {
        match set_text_once(db, key, value, lang, banner_url, banner_position).await {
            Ok(()) => return true,
            Err(err) if is_integrity_error(&err) => continue,
            Err(_) => return false,
        }
    }
    false
}

pub async fn set_banner(
    db: &Db,
    key: &str,
    banner_url: Option<&str>,
    banner_position: Option<&str>,
    lang: Option<&str>,
) -> bool {
    let result: DbResult<bool> = async {
        let (tail, binds) = by_key(db, key, lang);
        let mut tx = db.pool().begin().await?;
        let Some(row) = fetch_model::<BotText>(db, &mut tx, &tail, binds).await? else {
            return Ok(false);
        };
        db::update::<BotText>(
            db,
            &mut tx,
            vec![
                ("banner_url", banner_url.into()),
                ("banner_position", banner_position.into()),
            ],
            "WHERE id = ?",
            vec![row.id.into()],
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }
    .await;
    result.unwrap_or(false)
}

pub async fn get_all(db: &Db) -> Vec<BotText> {
    let result: DbResult<Vec<BotText>> = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<BotText>(db, &mut conn, "", vec![]).await
    }
    .await;
    result.unwrap_or_default()
}

pub async fn delete_text(db: &Db, key: &str, lang: Option<&str>) -> bool {
    let result: DbResult<bool> = async {
        let (tail, binds) = by_key(db, key, lang);
        let mut tx = db.pool().begin().await?;
        let Some(row) = fetch_model::<BotText>(db, &mut tx, &tail, binds).await? else {
            return Ok(false);
        };
        db::delete::<BotText>(db, &mut tx, "WHERE id = ?", vec![row.id.into()]).await?;
        tx.commit().await?;
        Ok(true)
    }
    .await;
    result.unwrap_or(false)
}
