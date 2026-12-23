pub mod callbacks;
pub mod guards;
pub mod helpers;
pub mod messages;
pub mod rich;
pub mod search;
pub mod states;
pub mod subscription_views;

use crate::framework::{CallbackEvent, CallbackFilter, EventCommon};
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::{ModuleSpec, PluginContext};

pub const MODULE_NAME: &str = "user.services";

pub fn module_spec() -> ModuleSpec {
    ModuleSpec::new(MODULE_NAME, setup)
        .required()
        .description("user service management flow")
}

fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(plugin)?;
    plugin.on_callback(
        CallbackFilter::new()
            .func_sync(|event: &CallbackEvent| callbacks::is_service_callback(&event.data_str())),
        bot_is_offline(|event: CallbackEvent| async move {
            let ctx = event.ctx().clone();
            callbacks::handle_service_callback(&ctx, &event).await
        }),
    )?;
    Ok(())
}
