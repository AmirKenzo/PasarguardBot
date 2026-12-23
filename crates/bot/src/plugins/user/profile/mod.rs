pub mod callbacks;
pub mod messages;
pub mod states;
pub mod texts;

use crate::framework::{CallbackEvent, CallbackFilter, HandlerResult, MessageFilter};
use crate::middlewares::decorators::bot_is_offline;
use crate::plugins::{ModuleSpec, PluginContext};
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};

pub const MODULE: ModuleSpec = ModuleSpec::new("user.profile", setup)
    .required()
    .description("User profile flow");

async fn back_to_profile(event: CallbackEvent) -> HandlerResult {
    debounce_callback(DEFAULT_DEBOUNCE_SECONDS, callbacks::back_to_profile)(event).await
}

fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .func(messages::menu_profile_filter),
        bot_is_offline(messages::menu_profile),
    )?;
    kenzo.on_callback(
        CallbackFilter::new().data(states::CALLBACK_BACK_TO_PROFILE),
        bot_is_offline(back_to_profile),
    )?;
    Ok(())
}
