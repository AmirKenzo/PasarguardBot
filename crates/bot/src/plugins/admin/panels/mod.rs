pub mod callbacks;
pub mod config_import_view;
pub mod locations_view;
pub mod messages;
pub mod service;
pub mod states;
pub mod webhook_view;

use crate::plugins::PluginContext;

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(kenzo)?;
    callbacks::register(kenzo)?;
    Ok(())
}
