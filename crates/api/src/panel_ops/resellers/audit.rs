use pgb_core::Db;
use pgb_core::time::now_secs;
use pgb_domain::db::{self, json_truthy};
use pgb_domain::models::AuditLog;
use pgb_domain::pyfmt::json_dumps_unicode;
use serde_json::{Map, Value};

use crate::auth::panel::PanelActor;

fn clip(text: &str, max: usize) -> Option<String> {
    let clipped: String = text.chars().take(max).collect();
    (!clipped.is_empty()).then_some(clipped)
}

pub async fn record(
    db: &Db,
    actor: &PanelActor,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<String>,
    detail: Option<Map<String, Value>>,
) {
    let detail = detail
        .map(Value::Object)
        .filter(json_truthy)
        .map(|value| json_dumps_unicode(&value));
    let values = vec![
        ("actor_id", Some(actor.user_id).into()),
        ("actor_username", clip(&actor.username(), 64).into()),
        ("action", action.chars().take(64).collect::<String>().into()),
        ("target_type", target_type.and_then(|kind| clip(kind, 40)).into()),
        (
            "target_id",
            target_id.as_deref().and_then(|id| clip(id, 64)).into(),
        ),
        ("detail", detail.into()),
        ("ip", clip(&actor.ip, 64).into()),
        ("created_at", now_secs().into()),
    ];
    let result = async {
        let mut conn = db.pool().acquire().await?;
        db::insert::<AuditLog>(db, &mut conn, values).await
    };
    if let Err(err) = result.await {
        tracing::error!("audit: could not write the audit entry for {action}: {err}");
    }
}
