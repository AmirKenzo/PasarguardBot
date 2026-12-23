use pgb_domain::db::{self, DbResult};
use pgb_domain::models::Service;
use pgb_services::Ctx;

use super::audit_record;
use crate::auth::panel::PanelActor;

pub async fn set_enabled(ctx: &Ctx, actor: &PanelActor, code: i64, enabled: bool) -> DbResult<bool> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    if db::fetch_model::<Service>(db, &mut tx, "WHERE code = ?", vec![code.into()])
        .await?
        .is_none()
    {
        return Ok(false);
    }
    db::update::<Service>(
        db,
        &mut tx,
        vec![("enable", enabled.into())],
        "WHERE code = ?",
        vec![code.into()],
    )
    .await?;
    tx.commit().await?;
    let action = if enabled {
        "service_enable"
    } else {
        "service_disable"
    };
    audit_record(ctx, actor, action, Some("service"), Some(code.to_string()), None).await;
    Ok(true)
}

pub async fn delete(ctx: &Ctx, actor: &PanelActor, code: i64) -> DbResult<bool> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let deleted = db::delete::<Service>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?;
    tx.commit().await?;
    if deleted == 0 {
        return Ok(false);
    }
    audit_record(
        ctx,
        actor,
        "service_delete",
        Some("service"),
        Some(code.to_string()),
        None,
    )
    .await;
    Ok(true)
}
