use pgb_core::i18n::tr;
use pgb_services::migration::{commit_migration, get_adapter};

use super::keyboards::{back_buttons, source_buttons};
use super::service::{get_pending, pop_pending, throttled};
use super::states::{
    AWAIT_FILE_STEP, CANCEL_CALLBACK, CONFIRM_CALLBACK, IMPORT_PROGRESS_EVERY, MENU_CALLBACK,
    SOURCE_DATA_KEY, SOURCE_PREFIX, SOURCE_STEP,
};
use super::texts::result_text;
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::plugins::PluginContext;
use crate::state;

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_callback(
        CallbackFilter::new().func_sync(move |event| callback_filter(&admins, event)),
        migration_callback,
    )?;
    Ok(())
}

fn callback_filter(admins: &[i64], event: &CallbackEvent) -> bool {
    if !admins.contains(&event.sender_id()) {
        return false;
    }
    let data = event.data_str();
    [MENU_CALLBACK, CONFIRM_CALLBACK, CANCEL_CALLBACK].contains(&data.as_str())
        || data.starts_with(SOURCE_PREFIX)
}

async fn run_import(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let admin_id = event.sender_id();
    let Some(resolved) = get_pending(admin_id) else {
        event
            .answer_alert(tr("admin_migration.nothing_to_import", &[]))
            .await?;
        return Ok(());
    };

    event.answer().await?;
    let progress_screen = |line: &str| tr("admin_migration.import_progress", &[("line", &line)]);
    event
        .edit(progress_screen(&tr("admin_migration.importing", &[])))
        .await?;
    let progress_event = event.clone();
    let progress = throttled(IMPORT_PROGRESS_EVERY, move |line: String| {
        let event = progress_event.clone();
        async move {
            let _ = event
                .edit(tr("admin_migration.import_progress", &[("line", &line)]))
                .await;
        }
    });
    let outcome = commit_migration(ctx, resolved, Some(&progress)).await;
    pop_pending(admin_id);
    let result = match outcome {
        Ok(result) => result,
        Err(err) => {
            tracing::error!("Migration: import run failed: {err:?}");
            event
                .edit(tr("admin_migration.import_failed", &[]))
                .buttons(back_buttons())
                .await?;
            return Ok(());
        }
    };

    state::set_step(ctx, admin_id, SOURCE_STEP).await;
    event.edit(result_text(&result)).buttons(back_buttons()).await?;
    Ok(())
}

async fn migration_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let data = event.data_str();
    let admin_id = event.sender_id();

    if data == CONFIRM_CALLBACK {
        return run_import(&event).await;
    }

    if let Some(slug) = data.strip_prefix(SOURCE_PREFIX) {
        let Some(adapter) = get_adapter(slug) else {
            event
                .answer_alert(tr("admin_migration.unknown_source", &[]))
                .await?;
            return Ok(());
        };
        state::set_data(ctx, admin_id, SOURCE_DATA_KEY, slug.to_string()).await;
        state::set_step(ctx, admin_id, AWAIT_FILE_STEP).await;
        event
            .edit(tr(
                "admin_migration.send_file",
                &[("source", &adapter.display_name())],
            ))
            .buttons(back_buttons())
            .await?;
        return Ok(());
    }

    pop_pending(admin_id);
    state::set_step(ctx, admin_id, SOURCE_STEP).await;
    let text = if data == MENU_CALLBACK {
        tr("admin_migration.menu", &[])
    } else {
        tr("admin_migration.cancelled", &[])
    };
    event.edit(text).buttons(source_buttons()).await?;
    Ok(())
}
