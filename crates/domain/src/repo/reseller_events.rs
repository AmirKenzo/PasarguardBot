use pgb_core::Db;
use pgb_core::time::now_secs;
use serde_json::{Map, Value};

use crate::db::{self, DbResult, SqlValue, fetch_models, placeholders};
use crate::models::ResellerEvent;
use crate::pyfmt::float_repr;

pub(crate) fn json_dumps_unicode(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, &mut out);
    out
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => match number.as_f64().filter(|_| number.is_f64()) {
            Some(value) => out.push_str(&float_repr(value)),
            None => out.push_str(&number.to_string()),
        },
        Value::String(text) => write_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_string(key, out);
                out.push_str(": ");
                write_value(item, out);
            }
            out.push('}');
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(crate) fn load_json_object(raw: Option<&str>) -> Map<String, Value> {
    match raw.filter(|text| !text.is_empty()) {
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        },
        None => Map::new(),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn add_event(
    db: &Db,
    kind: &str,
    title: &str,
    account_code: Option<i64>,
    telegram_id: Option<i64>,
    actor_id: Option<i64>,
    actor_role: Option<&str>,
    data: Option<&Map<String, Value>>,
    reseller_type: &str,
) -> bool {
    let data = data
        .filter(|map| !map.is_empty())
        .map(|map| json_dumps_unicode(&Value::Object(map.clone())));
    let result = async {
        let mut tx = db.pool().begin().await?;
        db::insert::<ResellerEvent>(
            db,
            &mut tx,
            vec![
                ("reseller_type", reseller_type.into()),
                ("account_code", account_code.into()),
                ("telegram_id", telegram_id.into()),
                ("kind", kind.into()),
                ("title", title.chars().take(128).collect::<String>().into()),
                ("actor_id", actor_id.into()),
                ("actor_role", actor_role.into()),
                ("data", data.into()),
                ("created_at", now_secs().into()),
            ],
        )
        .await?;
        tx.commit().await
    };
    match result.await {
        Ok(()) => true,
        Err(err) => {
            tracing::error!("Failed to add reseller event: {err}");
            false
        }
    }
}

pub async fn list_events(
    db: &Db,
    account_code: Option<i64>,
    telegram_id: Option<i64>,
    kinds: Option<&[&str]>,
    limit: i64,
    offset: i64,
) -> (Vec<ResellerEvent>, i64) {
    let mut filters = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if let Some(code) = account_code {
        filters.push("account_code = ?".to_string());
        binds.push(code.into());
    }
    if let Some(id) = telegram_id {
        filters.push("telegram_id = ?".to_string());
        binds.push(id.into());
    }
    if let Some(kinds) = kinds.filter(|kinds| !kinds.is_empty()) {
        filters.push(format!("kind IN ({})", placeholders(kinds.len())));
        binds.extend(kinds.iter().map(|kind| SqlValue::from(*kind)));
    }
    let where_sql = if filters.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", filters.join(" AND "))
    };
    let result: DbResult<(Vec<ResellerEvent>, i64)> = async {
        let mut conn = db.pool().acquire().await?;
        let count_sql = format!("SELECT COUNT(*) FROM reseller_events {where_sql}");
        let total = db::fetch_int(db, &mut conn, &count_sql, binds.clone())
            .await?
            .unwrap_or(0);
        let tail = format!("{where_sql} ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?");
        let mut page_binds = binds;
        page_binds.push(limit.into());
        page_binds.push(offset.into());
        let rows = fetch_models::<ResellerEvent>(db, &mut conn, tail.trim_start(), page_binds).await?;
        Ok((rows, total))
    }
    .await;
    match result {
        Ok(value) => value,
        Err(err) => {
            tracing::error!("Failed to list reseller events: {err}");
            (Vec::new(), 0)
        }
    }
}

pub async fn delete_events_before(db: &Db, cutoff_ts: i64) -> u64 {
    let result = async {
        let mut tx = db.pool().begin().await?;
        let removed =
            db::delete::<ResellerEvent>(db, &mut tx, "WHERE created_at < ?", vec![cutoff_ts.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(removed)
    };
    match result.await {
        Ok(removed) => removed,
        Err(err) => {
            tracing::error!("Failed to purge reseller events: {err}");
            0
        }
    }
}

pub fn load_data(event: &ResellerEvent) -> Map<String, Value> {
    load_json_object(event.data.as_deref())
}
