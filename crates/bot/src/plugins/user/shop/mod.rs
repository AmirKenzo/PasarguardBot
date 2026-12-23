pub mod callbacks;
pub mod helpers;
pub mod messages;
pub mod states;

use crate::plugins::{ModuleSpec, PluginContext};

pub fn spec() -> ModuleSpec {
    ModuleSpec::new("user.shop", setup)
        .required()
        .description("user shop purchase flow")
}

fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    messages::register(plugin)?;
    callbacks::register(plugin)
}
