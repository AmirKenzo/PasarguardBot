pub mod messages;
pub mod service;
pub mod texts;

use crate::plugins::PluginContext;

pub const MODULE_NAME: &str = "business.message";
pub const MODULE_DESCRIPTION: &str = "Telegram Business admin commands (id/add/remove/info/ip)";

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(kenzo)
}
