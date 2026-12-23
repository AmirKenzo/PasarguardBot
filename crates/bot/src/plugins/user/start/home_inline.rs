use pgb_core::i18n::tr;
use pgb_services::billing::user_state::set_step;

use super::helpers;
use crate::framework::{AnyEvent, CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::keyboards::home::bhome_buttons;
use crate::plugins::PluginContext;
use crate::plugins::admin::admin_home::callback_back_to_admin_panel;
use crate::plugins::user::balance::back_to_balance_callback;
use crate::plugins::user::help::callback_back_to_help;
use crate::plugins::user::profile::callbacks::back_to_profile;
use crate::plugins::user::reseller::helpers::show_reseller_panel_picker;
use crate::plugins::user::reseller::messages::send_my_resellers_list;
use crate::plugins::user::reseller::states::RESELLER_FLOW_MSG_KEY;
use crate::plugins::user::services::messages::my_services;
use crate::plugins::user::settings::advanced_settings_handler;
use crate::plugins::user::shop::messages::buy_service_handler;
use crate::plugins::user::support::support_menu;
use crate::plugins::user::trial::free_trial_handler;
use crate::shared::utils::maintenance::bot_is_offline;
use crate::state;

const HOME_PREFIX: &[u8] = b"home.";

fn home_callback_filter(event: &CallbackEvent) -> bool {
    event.data().starts_with(HOME_PREFIX)
}

async fn go_home(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    set_step(&ctx, user_id, "home").await;
    let welcome_text = helpers::fetch_welcome_text(&ctx).await;
    let markup = bhome_buttons(&ctx, user_id).await?;
    if event
        .edit(welcome_text.clone())
        .buttons(markup.clone())
        .send()
        .await
        .is_err()
    {
        event.respond(welcome_text).buttons(markup).send().await?;
    }
    Ok(())
}

async fn open_buy_reseller(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let step = state::get_step(&ctx, user_id).await.unwrap_or_default();
    if step == "panel" || step.starts_with("reseller_plan_") {
        state::set_step(&ctx, user_id, "home").await;
    }
    state::delete_data(&ctx, user_id, RESELLER_FLOW_MSG_KEY).await;
    show_reseller_panel_picker(&AnyEvent::Callback(event.clone())).await
}

async fn home_menu_callback(event: CallbackEvent) -> HandlerResult {
    let key = String::from_utf8_lossy(&event.data()[HOME_PREFIX.len()..]).to_string();
    if key == "admin_panel" {
        if !event.bot().is_admin(event.sender_id()) {
            event.answer_alert(tr("start.no_access", &[])).send().await?;
            return Ok(());
        }
        return callback_back_to_admin_panel(event).await;
    }
    event.answer().send().await?;

    match key.as_str() {
        "back" => go_home(&event).await,
        "add_balance" => back_to_balance_callback(event).await,
        "profile" => back_to_profile(event).await,
        "help" => callback_back_to_help(event).await,
        "buy_reseller" => open_buy_reseller(&event).await,
        "my_resellers" => send_my_resellers_list(&AnyEvent::Callback(event)).await,
        "services" => my_services(event.ctx(), event.clone()).await,
        "trial" => free_trial_handler(event).await,
        "buy_service" => buy_service_handler(event).await,
        "support" => support_menu(event).await,
        "advanced_settings" => advanced_settings_handler(event).await,
        _ => Ok(()),
    }
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_callback(
        CallbackFilter::new().func_sync(home_callback_filter),
        bot_is_offline(home_menu_callback),
    )?;
    Ok(())
}
