pub mod callbacks;
pub mod messages;
pub mod views;

use crate::plugins::PluginContext;

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    callbacks::register(kenzo)?;
    messages::register(kenzo)?;
    Ok(())
}
