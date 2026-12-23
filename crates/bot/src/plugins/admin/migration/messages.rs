use pgb_core::i18n::{is_text, tr};
use pgb_services::migration::{ParsedMigration, get_adapter, resolve_migration};
use serde_json::Value;

use super::keyboards::{confirm_buttons, source_buttons};
use super::service::{set_pending, throttled};
use super::states::{
    AWAIT_FILE_STEP, CONFIRM_STEP, MAX_FILE_SIZE, RESOLVE_PROGRESS_EVERY, SOURCE_DATA_KEY, SOURCE_STEP,
};
use super::texts::preview_text;
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::plugins::PluginContext;
use crate::state;

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new().incoming().func(move |event: MessageEvent| {
            let admins = admins.clone();
            async move { message_filter(&admins, event).await }
        }),
        migration_message,
    )?;
    Ok(())
}

async fn message_filter(admins: &[i64], event: MessageEvent) -> bool {
    if !admins.contains(&event.sender_id()) || !event.is_private() {
        return false;
    }
    if is_text("admin_menu.migration", event.text().trim()) {
        return true;
    }
    event.document().is_some()
        && state::get_step(event.ctx(), event.sender_id()).await.as_deref() == Some(AWAIT_FILE_STEP)
}

async fn migration_message(event: MessageEvent) -> HandlerResult {
    if is_text("admin_menu.migration", event.text().trim()) {
        show_source_menu(&event).await?;
    } else {
        handle_upload(&event).await?;
    }
    stop_propagation()
}

pub async fn show_source_menu(event: &MessageEvent) -> HandlerResult {
    state::set_step(event.ctx(), event.sender_id(), SOURCE_STEP).await;
    event
        .respond(tr("admin_migration.menu", &[]))
        .buttons(source_buttons())
        .await?;
    Ok(())
}

fn value_str(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

async fn handle_upload(event: &MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let file_name = event.file().and_then(|file| file.name).unwrap_or_default();
    if !file_name.to_lowercase().ends_with(".sql") {
        event.respond(tr("admin_migration.not_sql_file", &[])).await?;
        return Ok(());
    }
    let size = event.document().map(|document| document.size).unwrap_or(0);
    if size > MAX_FILE_SIZE {
        event.respond(tr("admin_migration.file_too_large", &[])).await?;
        return Ok(());
    }

    let slug = value_str(&state::get_data(ctx, user_id, SOURCE_DATA_KEY).await);
    let Some(adapter) = slug.as_deref().and_then(get_adapter) else {
        return show_source_menu(event).await;
    };

    let status = event.respond(tr("admin_migration.reading_file", &[])).await?;
    let parsed: Result<ParsedMigration, String> = async {
        let bytes = event
            .download_media()
            .await
            .map_err(|err| err.to_string())?
            .unwrap_or_default();
        tokio::task::spawn_blocking(move || adapter.parse(&String::from_utf8_lossy(&bytes)))
            .await
            .map_err(|err| err.to_string())?
    }
    .await;
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(err) => {
            tracing::error!("Migration: failed to parse uploaded backup: {err}");
            status
                .edit(tr("admin_migration.read_failed", &[("error", &err)]))
                .await?;
            return Ok(());
        }
    };

    status.edit(tr("admin_migration.checking_panels", &[])).await?;
    let progress_status = status.clone();
    let progress = throttled(RESOLVE_PROGRESS_EVERY, move |line: String| {
        let status = progress_status.clone();
        async move {
            let _ = status
                .edit(tr("admin_migration.check_progress", &[("line", &line)]))
                .await;
        }
    });
    let resolved = match resolve_migration(ctx, parsed, Some(&progress)).await {
        Ok(resolved) => resolved,
        Err(err) => {
            tracing::error!("Migration: failed to resolve parsed backup against panels: {err}");
            status
                .edit(tr("admin_migration.read_failed", &[("error", &err)]))
                .await?;
            return Ok(());
        }
    };

    let text = preview_text(&resolved);
    set_pending(user_id, resolved);
    state::set_step(ctx, user_id, CONFIRM_STEP).await;
    status.edit(text).buttons(confirm_buttons()).await?;
    Ok(())
}
