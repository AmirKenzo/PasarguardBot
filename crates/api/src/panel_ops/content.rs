use pgb_domain::db;
use pgb_domain::models::AuditLog;
use pgb_domain::pyfmt::{json_dumps_unicode, py_slice, py_strip};
use pgb_services::Ctx;
use serde_json::Value;

use crate::auth::panel::PanelActor;

fn clip(value: Option<&str>, limit: usize) -> Option<String> {
    let clipped = py_slice(value.unwrap_or(""), limit);
    (!clipped.is_empty()).then(|| clipped.to_string())
}

pub async fn audit(
    ctx: &Ctx,
    actor: &PanelActor,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<String>,
    detail: Option<Value>,
) {
    let detail = detail
        .filter(|detail| detail.as_object().is_none_or(|map| !map.is_empty()))
        .map(|detail| json_dumps_unicode(&detail));
    let created_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let result: db::DbResult<()> = async {
        let database = &ctx.app.db;
        let mut tx = database.pool().begin().await?;
        db::insert::<AuditLog>(
            database,
            &mut tx,
            vec![
                ("actor_id", actor.user_id.into()),
                ("actor_username", clip(Some(&actor.username()), 64).into()),
                ("action", py_slice(action, 64).into()),
                ("target_type", clip(target_type, 40).into()),
                ("target_id", clip(target_id.as_deref(), 64).into()),
                ("detail", detail.into()),
                ("ip", clip(Some(&actor.ip), 64).into()),
                ("created_at", created_at.into()),
            ],
        )
        .await?;
        tx.commit().await
    }
    .await;
    if let Err(err) = result {
        tracing::error!("audit: could not write the audit entry for {action}: {err}");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidIcon;

pub fn parse_icon(raw: &str) -> Result<Option<i64>, InvalidIcon> {
    let text = py_strip(raw);
    if text.is_empty() {
        return Ok(None);
    }
    let digits = |s: &str| -> String { s.chars().take_while(char::is_ascii_digit).collect() };
    let found = if text.chars().all(|c| c.is_ascii_digit()) {
        Some(text.to_string())
    } else {
        ["emoji/", "tg://emoji?id="].iter().find_map(|marker| {
            text.match_indices(marker)
                .map(|(index, _)| digits(&text[index + marker.len()..]))
                .find(|d| !d.is_empty())
        })
    };
    found
        .and_then(|digits| digits.parse::<i64>().ok())
        .map(Some)
        .ok_or(InvalidIcon)
}
