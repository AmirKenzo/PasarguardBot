use crate::keyboards::registry::static_text;
use pgb_services::billing::user_state::{clear_user, set_step};

use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::keyboards::home::bhome_buttons;
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::offline_callback;
use crate::plugins::user::start::fetch_welcome_text;
use crate::shared::guards::callback_guards::SESSION_RESTART_CALLBACK;
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};

pub const MODULE_NAME: &str = "user.navigation";
pub const MODULE_DESCRIPTION: &str = "Shared user navigation callbacks (cancel-to-home, no-op buttons)";

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_callback(
        CallbackFilter::new().data("DataCancel"),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, offline_callback(data_cancel_callback)),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data(SESSION_RESTART_CALLBACK),
        debounce_callback(
            DEFAULT_DEBOUNCE_SECONDS,
            offline_callback(session_restart_callback),
        ),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data("none"),
        bot_is_offline(callback_noop_disabled),
    )?;
    plugin.on_callback(
        CallbackFilter::new().data("no_action"),
        bot_is_offline(callback_noop_ghost),
    )?;
    Ok(())
}

async fn send_home(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let text = fetch_welcome_text(&ctx).await;
    let markup = bhome_buttons(&ctx, user_id).await?;
    let _ = event.delete().await;
    event.respond(text).buttons(markup).send().await?;
    set_step(&ctx, user_id, "home").await;
    stop_propagation()
}

async fn data_cancel_callback(event: CallbackEvent) -> HandlerResult {
    send_home(&event).await
}

async fn session_restart_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    clear_user(&ctx, event.sender_id()).await;
    send_home(&event).await
}

async fn callback_noop_disabled(event: CallbackEvent) -> HandlerResult {
    event
        .answer()
        .message(static_text("navigation.not_active_yet"))
        .alert(false)
        .send()
        .await?;
    Ok(())
}

async fn callback_noop_ghost(event: CallbackEvent) -> HandlerResult {
    event.answer().message("👻").alert(false).send().await?;
    Ok(())
}
