use pgb_core::i18n::{fa, fa_with};
pub mod admin_transfer;
pub mod panel_settings;
pub mod queries;
pub mod service_admin;

use pgb_core::time::now_secs;
use pgb_domain::db::{self, SqlValue};
use pgb_domain::models::{AuditLog, Panels, User};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::wallet_ledger::{self, Change, Reason};
use pgb_domain::repo::{bot_texts, panels as panel_repo, user as user_repo};
use pgb_services::Ctx;
use pgb_telegram::{ParseMode, TextMessage};
use serde_json::{Map, Value, json};

use crate::auth::panel::PanelActor;

fn clip(text: &str, max: usize) -> Option<String> {
    let clipped: String = text.chars().take(max).collect();
    (!clipped.is_empty()).then_some(clipped)
}

pub async fn audit_record(
    ctx: &Ctx,
    actor: &PanelActor,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<String>,
    detail: Option<Value>,
) {
    record(
        ctx,
        Some(actor.user_id),
        Some(&actor.username()),
        action,
        target_type,
        target_id,
        detail,
        Some(&actor.ip),
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
pub async fn record(
    ctx: &Ctx,
    actor_id: Option<i64>,
    actor_username: Option<&str>,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<String>,
    detail: Option<Value>,
    ip: Option<&str>,
) {
    let detail = detail
        .filter(|value| match value {
            Value::Object(map) => !map.is_empty(),
            Value::Null => false,
            _ => true,
        })
        .map(|value| pgb_domain::pyfmt::json_dumps_unicode(&value));
    let values: Vec<(&str, SqlValue)> = vec![
        ("actor_id", actor_id.into()),
        (
            "actor_username",
            actor_username.and_then(|name| clip(name, 64)).into(),
        ),
        ("action", clip(action, 64).unwrap_or_default().into()),
        ("target_type", target_type.and_then(|kind| clip(kind, 40)).into()),
        ("target_id", target_id.and_then(|id| clip(&id, 64)).into()),
        ("detail", detail.into()),
        ("ip", ip.and_then(|ip| clip(ip, 64)).into()),
        ("created_at", now_secs().into()),
    ];
    let db = &ctx.app.db;
    let result: Result<(), sqlx::Error> = async {
        let mut tx = db.pool().begin().await?;
        db::insert::<AuditLog>(db, &mut tx, values).await?;
        tx.commit().await
    }
    .await;
    if let Err(err) = result {
        tracing::error!("audit: could not write the audit entry for {action}: {err}");
    }
}

pub fn detail(pairs: Vec<(&str, Value)>) -> Option<Value> {
    let map: Map<String, Value> = pairs
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    Some(Value::Object(map))
}

pub async fn notify_user(ctx: &Ctx, user_id: i64, text: &str) {
    let message = TextMessage::new(text, ParseMode::CustomMarkdown);
    if let Err(err) = ctx.tg.send_message(user_id, &message).await {
        tracing::info!("panel: could not notify user {user_id}: {err}");
    }
}

pub async fn adjust_balance(
    ctx: &Ctx,
    actor: &PanelActor,
    user_id: i64,
    delta: i64,
    notify: bool,
) -> anyhow::Result<Option<i64>> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let Some(current) = wallet_ledger::lock_balance(db, &mut tx, user_id).await? else {
        return Ok(None);
    };
    let new_balance = (current + delta).max(0);
    wallet_ledger::set_balance(
        db,
        &mut tx,
        user_id,
        current,
        new_balance,
        &Change::new(Reason::AdminAdjust).by(actor.user_id),
    )
    .await?;
    tx.commit().await?;

    audit_record(
        ctx,
        actor,
        if delta >= 0 {
            "balance_add"
        } else {
            "balance_subtract"
        },
        Some("user"),
        Some(user_id.to_string()),
        detail(vec![
            ("delta", json!(delta)),
            ("from", json!(current)),
            ("to", json!(new_balance)),
        ]),
    )
    .await;
    if notify {
        let text = if delta >= 0 {
            fa_with(
                "api_users.balance_added_notice",
                &[
                    ("amount", &fmt_int_commas(delta)),
                    ("balance", &fmt_int_commas(new_balance)),
                ],
            )
        } else {
            fa_with(
                "api_users.balance_deducted_notice",
                &[
                    ("amount", &fmt_int_commas(delta.abs())),
                    ("balance", &fmt_int_commas(new_balance)),
                ],
            )
        };
        notify_user(ctx, user_id, &text).await;
    }
    Ok(Some(new_balance))
}

pub async fn set_user_block(
    ctx: &Ctx,
    actor: &PanelActor,
    user_id: i64,
    blocked: bool,
    notify: bool,
) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    if db::fetch_model::<User>(db, &mut tx, "WHERE id = ?", vec![user_id.into()])
        .await?
        .is_none()
    {
        return Ok(false);
    }
    if blocked {
        db::update::<User>(
            db,
            &mut tx,
            vec![("status", "ban".into())],
            "WHERE id = ?",
            vec![user_id.into()],
        )
        .await?;
    } else {
        db::update::<User>(
            db,
            &mut tx,
            vec![("status", SqlValue::null_text())],
            "WHERE id = ? AND status = ?",
            vec![user_id.into(), "ban".into()],
        )
        .await?;
    }
    tx.commit().await?;
    user_repo::invalidate_user_status_cache(user_id);
    audit_record(
        ctx,
        actor,
        if blocked { "user_block" } else { "user_unblock" },
        Some("user"),
        Some(user_id.to_string()),
        None,
    )
    .await;
    if notify {
        let text = if blocked {
            fa("api_users.blocked_notice")
        } else {
            fa("api_users.unblocked_notice")
        };
        notify_user(ctx, user_id, text).await;
    }
    Ok(true)
}

pub async fn set_user_phone(
    ctx: &Ctx,
    actor: &PanelActor,
    user_id: i64,
    phone: Option<&str>,
) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    if db::fetch_model::<User>(db, &mut tx, "WHERE id = ?", vec![user_id.into()])
        .await?
        .is_none()
    {
        return Ok(false);
    }
    db::update::<User>(
        db,
        &mut tx,
        vec![("number", phone.into())],
        "WHERE id = ?",
        vec![user_id.into()],
    )
    .await?;
    tx.commit().await?;
    audit_record(
        ctx,
        actor,
        if phone.is_some() {
            "user_phone_set"
        } else {
            "user_phone_clear"
        },
        Some("user"),
        Some(user_id.to_string()),
        None,
    )
    .await;
    Ok(true)
}

pub async fn send_user_message(ctx: &Ctx, actor: &PanelActor, user_id: i64, text: &str) {
    notify_user(
        ctx,
        user_id,
        &fa_with("api_users.admin_message", &[("text", &text)]),
    )
    .await;
    audit_record(
        ctx,
        actor,
        "user_message",
        Some("user"),
        Some(user_id.to_string()),
        detail(vec![("length", json!(text.chars().count()))]),
    )
    .await;
}

pub async fn upsert_panel(
    ctx: &Ctx,
    actor: &PanelActor,
    code: i64,
    values: Vec<(&str, Value)>,
) -> anyhow::Result<i64> {
    let mut fields: Vec<String> = values.iter().map(|(key, _)| key.to_string()).collect();
    fields.sort();
    panel_repo::update_panel(&ctx.app.db, code, values).await?;
    audit_record(
        ctx,
        actor,
        "panel_update",
        Some("panel"),
        Some(code.to_string()),
        detail(vec![("fields", json!(fields))]),
    )
    .await;
    Ok(code)
}

pub async fn delete_panel(ctx: &Ctx, actor: &PanelActor, code: i64) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let mut tx = db.pool().begin().await?;
    let deleted = db::delete::<Panels>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?;
    tx.commit().await?;
    if deleted == 0 {
        return Ok(false);
    }
    bot_texts::delete_text(db, &bot_texts::panel_locations_text_key(code), None).await;
    audit_record(
        ctx,
        actor,
        "panel_delete",
        Some("panel"),
        Some(code.to_string()),
        None,
    )
    .await;
    Ok(true)
}
