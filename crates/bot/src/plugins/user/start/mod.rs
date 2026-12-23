mod callbacks;
pub mod helpers;
mod home_inline;
mod messages;

pub use helpers::fetch_welcome_text;

use crate::plugins::PluginContext;

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(plugin)?;
    callbacks::register(plugin)?;
    home_inline::register(plugin)?;
    Ok(())
}
