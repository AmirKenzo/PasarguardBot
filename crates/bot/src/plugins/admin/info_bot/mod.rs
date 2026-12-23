pub mod callbacks;
pub mod keyboards;
pub mod messages;
pub mod rich;
pub mod service;
pub mod states;
pub mod system_metrics;
pub mod top_customers;

use crate::plugins::PluginContext;

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(kenzo)?;
    callbacks::register(kenzo)
}
