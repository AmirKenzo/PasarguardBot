use pgb_core::telemetry::Shutdown;
use pgb_domain::repo::{keyboards as keyboards_repo, settings as settings_repo};
use pgb_services::Ctx;

pub mod framework;
pub mod keyboards;
pub mod middlewares;
pub mod plugins;
pub mod shared;
pub mod state;

use framework::Bot;
use plugins::PluginManager;

fn log_runtime_versions() {
    tracing::info!(
        "[VERSION] app={} grammers=0.11.0 layer={}",
        env!("CARGO_PKG_VERSION"),
        grammers_tl_types::LAYER
    );
}

async fn resume_broadcast_monitors(bot: &Bot) {
    plugins::admin::send2all::resume_broadcast_monitors(bot.ctx()).await;
}

pub async fn run(ctx: Ctx, shutdown: Shutdown) -> anyhow::Result<()> {
    settings_repo::add_default_settings(&ctx.app.db).await;
    keyboards_repo::initialize_default_buttons(&ctx.app.db).await;
    tracing::info!("[TELEGRAM] Bot connected");
    log_runtime_versions();

    let bot = Bot::new(ctx.clone());
    middlewares::register_global_middlewares(&bot)?;
    PluginManager::default().load_all(&bot)?;

    pgb_services::broadcast::manager::manager()
        .resume_running_broadcasts(&ctx)
        .await;
    resume_broadcast_monitors(&bot).await;

    let updates = ctx.tg.start_updates().await?;
    framework::runner::run_updates(bot, updates, shutdown).await;
    tracing::info!("[TELEGRAM] Bot disconnected");
    Ok(())
}
