pub mod callbacks;
pub mod keyboards;
pub mod messages;
pub mod service;
pub mod states;

pub use service::show_discount_codes;

use crate::plugins::PluginContext;

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(kenzo)?;
    callbacks::register(kenzo)?;
    Ok(())
}
