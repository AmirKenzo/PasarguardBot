use std::future::Future;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context;
use pgb_core::telemetry::{self, Shutdown};
use pgb_core::{AppContext, Config};
use pgb_migrate::LegacySecrets;
use pgb_services::Ctx;
use pgb_telegram::TelegramClient;
use tokio::task::JoinSet;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// `docker stop` kills the container after 10 seconds.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(9);
const PARTS_GRACE: Duration = Duration::from_secs(8);
const MAX_WORKER_THREADS: usize = 4;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let only_migrate = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--version"] => {
            println!("pasarguardbot {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        [] => false,
        ["migrate"] => true,
        _ => {
            eprintln!("usage: pasarguardbot [migrate | --version]");
            return ExitCode::from(2);
        }
    };
    match start(only_migrate) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("pasarguardbot: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn start(only_migrate: bool) -> anyhow::Result<ExitCode> {
    let config = Config::load()?;
    config
        .create_folders()
        .context("cannot create the logs, sessions and data folders")?;
    telemetry::init_logging(&config);
    // axum-server, sqlx, reqwest and redis share rustls, which does not choose a provider itself.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers.min(MAX_WORKER_THREADS))
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        let shutdown = stop_on_signal()?;
        if only_migrate {
            return within_grace(migrate(&config), &shutdown).await;
        }
        within_grace(run(config, shutdown.clone()), &shutdown).await
    });
    runtime.shutdown_background();
    Ok(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!("[BOOT] stopped: {err:#}");
            ExitCode::FAILURE
        }
    })
}

async fn within_grace(
    work: impl Future<Output = anyhow::Result<()>>,
    shutdown: &Shutdown,
) -> anyhow::Result<()> {
    let expired = async {
        shutdown.cancelled().await;
        tokio::time::sleep(SHUTDOWN_GRACE).await;
    };
    tokio::select! {
        result = work => result,
        () = expired => {
            tracing::warn!("[BOOT] still busy after {}s; exiting anyway", SHUTDOWN_GRACE.as_secs());
            Ok(())
        }
    }
}

async fn migrate(config: &Config) -> anyhow::Result<()> {
    let secrets = LegacySecrets::load(&config.env_file()).await?;
    let pool = pgb_core::db::connect_mysql(config).await?;
    let applied = pgb_migrate::upgrade(&pool, &secrets).await?;
    pool.close().await;
    if applied.is_empty() {
        tracing::info!("[BOOT] the database is up to date");
    } else {
        tracing::info!("[BOOT] applied {} database revisions", applied.len());
    }
    Ok(())
}

async fn connect(config: Config) -> anyhow::Result<Ctx> {
    let app = AppContext::init(config).await?;
    pgb_domain::repo::secrets::ensure_secrets(&app.db).await?;
    let tg = TelegramClient::connect(&app.config)
        .await
        .context("cannot sign in to Telegram")?;
    Ok(Ctx::new(app, tg))
}

async fn run(config: Config, shutdown: Shutdown) -> anyhow::Result<()> {
    tracing::info!("[BOOT] PasarguardBot {} is starting", pgb_core::APP_VERSION);
    migrate(&config).await?;
    let ctx = tokio::select! {
        ctx = connect(config) => ctx?,
        () = shutdown.cancelled() => return Ok(()),
    };

    let mut parts = JoinSet::new();
    if ctx.app.config.send_queue_enabled {
        let (queue, stop) = (ctx.queue_worker(), shutdown.clone());
        parts.spawn(async move { queue.run(stop).await });
    }
    parts.spawn(pgb_worker::run(ctx.clone(), shutdown.clone()));
    {
        let (ctx, stop) = (ctx.clone(), shutdown.clone());
        parts.spawn(async move {
            if let Err(err) = pgb_api::serve(ctx, stop).await {
                tracing::error!("[API] stopped: {err:#}");
            }
        });
    }
    let bot = tokio::spawn(pgb_bot::run(ctx.clone(), shutdown.clone())).await;
    let stopped_by_signal = shutdown.is_cancelled();
    tracing::info!("[BOOT] shutting down");
    shutdown.cancel();

    let drain = async {
        while parts.join_next().await.is_some() {}
        ctx.finish_logs().await;
    };
    if tokio::time::timeout(PARTS_GRACE, drain).await.is_err() {
        tracing::warn!("[BOOT] some tasks did not stop in time");
    }
    ctx.tg.shutdown().await;
    ctx.app.db.close().await;
    bot.context("the bot crashed")?.context("the bot stopped")?;
    anyhow::ensure!(stopped_by_signal, "the bot stopped receiving updates");
    Ok(())
}

// The first process of a container ignores SIGTERM until a handler is installed.
fn stop_on_signal() -> std::io::Result<Shutdown> {
    let shutdown = Shutdown::new();
    let stop = shutdown.clone();
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        tokio::spawn(async move {
            tokio::select! {
                _ = term.recv() => {}
                _ = interrupt.recv() => {}
            }
            stop.cancel();
        });
    }
    #[cfg(not(unix))]
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        stop.cancel();
    });
    Ok(shutdown)
}
