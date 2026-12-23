pub mod callbacks;
pub mod keyboards;
pub mod messages;
pub mod states;
pub mod texts;

use crate::plugins::PluginContext;

pub use callbacks::resume_broadcast_monitors;

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(kenzo)?;
    callbacks::register(kenzo)?;
    Ok(())
}
