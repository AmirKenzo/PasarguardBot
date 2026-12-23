pub mod bot_reseller;
pub mod callbacks;
pub mod helpers;
pub mod keyboards;
pub mod messages;
pub mod states;

use crate::plugins::{ModuleSpec, PluginContext};

pub const MODULE: ModuleSpec = ModuleSpec::new("user.reseller", setup)
    .order(1010)
    .required()
    .description("user reseller purchase and account management");

fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(kenzo)?;
    callbacks::register(kenzo)?;
    bot_reseller::register(kenzo)?;
    Ok(())
}
