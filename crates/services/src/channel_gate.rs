use std::sync::Arc;
use std::time::Duration;

use grammers_tl_types as tl;
use pgb_domain::models::Channel;
use pgb_domain::repo::channels as channels_repo;
use pgb_telegram::TgError;
use tokio::sync::Semaphore;

use crate::Ctx;
use crate::billing::user_state::{delete_app_cache, get_app_cache, set_app_cache};

const CHANNEL_GATE_TTL_SECONDS: i64 = 600;
const CHANNEL_GATE_GEN_KEY: &str = "chgate:gen";
const CHANNEL_GATE_OK_PREFIX: &str = "chgate:ok";
const MAX_CONCURRENT_CHECKS: usize = 5;

async fn channel_gate_generation(ctx: &Ctx) -> String {
    get_app_cache(ctx, CHANNEL_GATE_GEN_KEY)
        .await
        .filter(|g| !g.is_empty())
        .unwrap_or_else(|| "0".into())
}

pub async fn bump_channel_gate_generation(ctx: &Ctx) {
    let current = get_app_cache(ctx, CHANNEL_GATE_GEN_KEY).await;
    let next = match current.as_deref().filter(|g| !g.is_empty()) {
        None => "1".to_string(),
        Some(raw) => raw
            .trim()
            .parse::<i64>()
            .map_or_else(|_| "1".to_string(), |g| (g + 1).to_string()),
    };
    set_app_cache(ctx, CHANNEL_GATE_GEN_KEY, &next, 0).await;
}

fn ok_cache_key(user_id: i64, generation: &str) -> String {
    format!("{CHANNEL_GATE_OK_PREFIX}:{generation}:{user_id}")
}

async fn input_channel(ctx: &Ctx, channel_id: i64) -> Result<tl::enums::InputChannel, TgError> {
    match ctx.tg.resolve_peer(channel_id).await? {
        tl::enums::InputPeer::Channel(c) => Ok(tl::enums::InputChannel::Channel(tl::types::InputChannel {
            channel_id: c.channel_id,
            access_hash: c.access_hash,
        })),
        _ => Err(TgError::Invalid(format!(
            "Cannot cast {channel_id} to any kind of InputChannel."
        ))),
    }
}

async fn participant_check(ctx: &Ctx, user_id: i64, channel_id: i64) -> Result<(), TgError> {
    let channel = input_channel(ctx, channel_id).await?;
    let participant = ctx.tg.resolve_peer(user_id).await?;
    ctx.tg
        .invoke(tl::functions::channels::GetParticipant { channel, participant })
        .await
        .map(drop)
}

async fn check_user_in_channel(ctx: &Ctx, user_id: i64, channel: &Channel) -> Option<Channel> {
    loop {
        match participant_check(ctx, user_id, channel.id).await {
            Ok(()) => return None,
            Err(err) if err.rpc_name() == Some("USER_NOT_PARTICIPANT") => {
                return Some(channel.clone());
            }
            Err(TgError::FloodWait { seconds }) => {
                tracing::warn!("flood wait while checking a lock channel: {seconds}s");
                tokio::time::sleep(Duration::from_secs_f64(f64::from(seconds) + 1.0)).await;
            }
            Err(err) => {
                tracing::error!("lock channel check failed channel={}: {err}", channel.id);
                return Some(channel.clone());
            }
        }
    }
}

pub async fn check_user_channels(ctx: &Ctx, user_id: i64, channels: &[Channel]) -> Vec<Channel> {
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CHECKS));
    let mut tasks = Vec::with_capacity(channels.len());
    for channel in channels {
        let (ctx, channel, semaphore) = (ctx.clone(), channel.clone(), Arc::clone(&semaphore));
        tasks.push(tokio::spawn(async move {
            let _permit = semaphore.acquire().await.ok()?;
            check_user_in_channel(&ctx, user_id, &channel).await
        }));
    }
    let mut not_joined = Vec::new();
    for (task, channel) in tasks.into_iter().zip(channels) {
        match task.await {
            Ok(Some(missing)) => not_joined.push(missing),
            Ok(None) => {}
            Err(_) => not_joined.push(channel.clone()),
        }
    }
    not_joined
}

pub async fn get_not_joined_channels(
    ctx: &Ctx,
    user_id: i64,
    bypass_cache: bool,
) -> anyhow::Result<Vec<Channel>> {
    let generation = channel_gate_generation(ctx).await;
    let ok_key = ok_cache_key(user_id, &generation);
    if !bypass_cache && get_app_cache(ctx, &ok_key).await.as_deref() == Some("1") {
        return Ok(Vec::new());
    }
    let channels = channels_repo::get_all_channels(&ctx.app.db).await?;
    if channels.is_empty() {
        return Ok(Vec::new());
    }
    let not_joined = check_user_channels(ctx, user_id, &channels).await;
    if not_joined.is_empty() {
        set_app_cache(ctx, &ok_key, "1", CHANNEL_GATE_TTL_SECONDS).await;
    } else {
        delete_app_cache(ctx, &ok_key).await;
    }
    Ok(not_joined)
}
