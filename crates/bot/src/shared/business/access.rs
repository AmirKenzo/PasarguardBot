use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use grammers_tl_types as tl;
use pgb_services::Ctx;
use serde_json::{Map, Value, json};

const CONNECTIONS_FILE: &str = "business_connections.json";
const LEGACY_CONNECTIONS_FILE: &str = "business_connections.txt";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusinessConnectionRecord {
    pub user_id: i64,
    pub connection_id: String,
}

type Connections = BTreeMap<i64, BusinessConnectionRecord>;

// Handlers run concurrently; serialize every read-modify-write of the connections file.
static CONNECTIONS_LOCK: Mutex<()> = Mutex::new(());

fn connections_guard() -> MutexGuard<'static, ()> {
    CONNECTIONS_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn business_connections_file(ctx: &Ctx) -> PathBuf {
    ctx.app.config.project_root.join(CONNECTIONS_FILE)
}

pub fn is_business_admin(ctx: &Ctx, user_id: Option<i64>) -> bool {
    user_id.is_some_and(|id| ctx.app.config.admin_ids.contains(&id))
}

fn parse_record(raw: &Value, user_id: i64) -> Option<BusinessConnectionRecord> {
    match raw {
        Value::String(connection_id) => Some(BusinessConnectionRecord {
            user_id,
            connection_id: connection_id.clone(),
        }),
        Value::Object(map) => {
            let record_user = match map.get("user_id") {
                None => user_id,
                Some(Value::Number(n)) => n.as_i64()?,
                Some(Value::String(s)) => s.trim().parse().ok()?,
                Some(Value::Bool(b)) => i64::from(*b),
                Some(_) => return None,
            };
            let connection_id = match map.get("connection_id")? {
                Value::String(s) => s.clone(),
                Value::Null => "None".to_string(),
                other => other.to_string(),
            };
            Some(BusinessConnectionRecord {
                user_id: record_user,
                connection_id,
            })
        }
        _ => None,
    }
}

fn write_connections(path: &Path, connections: &Connections) {
    let payload: Map<String, Value> = connections
        .iter()
        .map(|(user_id, record)| {
            (
                user_id.to_string(),
                json!({"user_id": user_id, "connection_id": record.connection_id}),
            )
        })
        .collect();
    let text = serde_json::to_string_pretty(&Value::Object(payload)).unwrap_or_default() + "\n";
    // Write to a temp file and rename so readers never see a half-written file.
    let tmp = path.with_extension("json.tmp");
    match std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path)) {
        Ok(()) => tracing::info!("Saved business connections to {}", path.display()),
        Err(err) => tracing::error!("Could not save business connections to {}: {err}", path.display()),
    }
}

fn import_txt_if_needed(path: &Path) -> Connections {
    let txt_path = path.with_file_name(LEGACY_CONNECTIONS_FILE);
    let Ok(content) = std::fs::read_to_string(&txt_path) else {
        return Connections::new();
    };
    let mut connections = Connections::new();
    for line in content.lines() {
        let line = line.trim();
        let Some((user_part, connection_id)) = line.split_once(':') else {
            continue;
        };
        let Ok(user_id) = user_part.trim().parse::<i64>() else {
            continue;
        };
        connections.insert(
            user_id,
            BusinessConnectionRecord {
                user_id,
                connection_id: connection_id.trim().to_string(),
            },
        );
    }
    if !connections.is_empty() {
        tracing::info!(
            "Imported {} business connection(s) from txt into JSON",
            connections.len()
        );
        write_connections(path, &connections);
        let _ = std::fs::remove_file(&txt_path);
    }
    connections
}

fn read_connections(path: &Path) -> Connections {
    if !path.is_file() {
        return import_txt_if_needed(path);
    }
    let raw: Value = match std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
    {
        Some(raw) => raw,
        None => {
            tracing::warn!("Invalid JSON in {}, treating as empty", path.display());
            return Connections::new();
        }
    };
    let Value::Object(map) = raw else {
        return Connections::new();
    };
    let mut connections = Connections::new();
    for (key, value) in &map {
        let Ok(user_id) = key.trim().parse::<i64>() else {
            continue;
        };
        if let Some(record) = parse_record(value, user_id) {
            connections.insert(user_id, record);
        }
    }
    connections
}

fn load_connections(ctx: &Ctx) -> Connections {
    let _guard = connections_guard();
    load_connections_unlocked(ctx)
}

fn load_connections_unlocked(ctx: &Ctx) -> Connections {
    let path = business_connections_file(ctx);
    let stored = read_connections(&path);
    let pruned: Connections = stored
        .iter()
        .filter(|(user_id, _)| ctx.app.config.admin_ids.contains(user_id))
        .map(|(user_id, record)| (*user_id, record.clone()))
        .collect();
    if pruned != stored {
        write_connections(&path, &pruned);
    }
    pruned
}

fn connection_exists(ctx: &Ctx, connection_id: &str) -> bool {
    load_connections(ctx)
        .values()
        .any(|record| record.connection_id == connection_id)
}

pub fn register_connection(ctx: &Ctx, connection_id: &str, user_id: i64) {
    if !is_business_admin(ctx, Some(user_id)) {
        tracing::warn!(
            "Skipped business connection register for non-admin user_id={user_id} connection_id={connection_id}"
        );
        return;
    }
    let _guard = connections_guard();
    let mut connections = load_connections_unlocked(ctx);
    connections.insert(
        user_id,
        BusinessConnectionRecord {
            user_id,
            connection_id: connection_id.to_string(),
        },
    );
    write_connections(&business_connections_file(ctx), &connections);
    tracing::info!("Registered business connection user_id={user_id} connection_id={connection_id}");
}

pub fn get_connection_user_id(ctx: &Ctx, connection_id: &str) -> Option<i64> {
    load_connections(ctx)
        .into_iter()
        .find(|(_, record)| record.connection_id == connection_id)
        .map(|(user_id, _)| user_id)
}

fn extract_bot_connection(updates: &tl::enums::Updates) -> Option<tl::types::BotBusinessConnection> {
    let list = match updates {
        tl::enums::Updates::Updates(u) => &u.updates,
        tl::enums::Updates::Combined(u) => &u.updates,
        tl::enums::Updates::UpdateShort(u) => std::slice::from_ref(&u.update),
        _ => return None,
    };
    list.iter().find_map(|update| match update {
        tl::enums::Update::BotBusinessConnect(connect) => {
            let tl::enums::BotBusinessConnection::Connection(connection) = &connect.connection;
            Some(connection.clone())
        }
        _ => None,
    })
}

pub async fn resolve_connection(ctx: &Ctx, connection_id: &str) -> Option<BusinessConnectionRecord> {
    let request = tl::functions::account::GetBotBusinessConnection {
        connection_id: connection_id.to_string(),
    };
    let updates = match ctx.tg.invoke(request).await {
        Ok(updates) => updates,
        Err(err) => {
            tracing::warn!("Could not resolve business connection {connection_id}: {err}");
            return None;
        }
    };
    let connection = extract_bot_connection(&updates)?;
    Some(BusinessConnectionRecord {
        user_id: connection.user_id,
        connection_id: connection.connection_id,
    })
}

pub async fn ensure_connection_allowed(ctx: &Ctx, connection_id: &str, sender_id: Option<i64>) -> bool {
    if connection_id.trim().is_empty() {
        tracing::warn!("Business update without connection_id ignored: sender_id={sender_id:?}");
        return false;
    }
    if connection_exists(ctx, connection_id) {
        return true;
    }
    if let Some(resolved) = resolve_connection(ctx, connection_id).await
        && is_business_admin(ctx, Some(resolved.user_id))
    {
        register_connection(ctx, &resolved.connection_id, resolved.user_id);
        tracing::info!(
            "Auto-registered business connection user_id={} connection_id={}",
            resolved.user_id,
            resolved.connection_id
        );
        return true;
    }
    if let Some(sender) = sender_id.filter(|id| is_business_admin(ctx, Some(*id))) {
        register_connection(ctx, connection_id, sender);
        tracing::info!("Registered business connection from admin sender_id={sender}");
        return true;
    }
    tracing::warn!(
        "Business connection denied: connection_id={connection_id} sender_id={sender_id:?} admins={:?} file={}",
        ctx.app.config.admin_ids,
        business_connections_file(ctx).display()
    );
    false
}

pub fn is_admin_business_sender(
    ctx: &Ctx,
    update: &tl::types::UpdateBotNewBusinessMessage,
    sender_id: Option<i64>,
) -> bool {
    if is_business_admin(ctx, sender_id) {
        return true;
    }
    let outgoing = matches!(&update.message, tl::enums::Message::Message(m) if m.out);
    if outgoing {
        let owner = get_connection_user_id(ctx, &update.connection_id);
        return is_business_admin(ctx, owner);
    }
    false
}

pub fn get_sender_id(message: &tl::types::Message) -> Option<i64> {
    match &message.from_id {
        Some(tl::enums::Peer::User(user)) => Some(user.user_id),
        _ => None,
    }
}
