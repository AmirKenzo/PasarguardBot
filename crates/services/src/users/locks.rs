use std::time::Duration;

use tokio::time::Instant;

use crate::Ctx;

const SERVICE_LOCK: &str = "service_change";
const RESELLER_ACCOUNT_LOCK: &str = "reseller_account_change";
const CHANGE_TTL_SECONDS: i64 = 180;
const SERVICE_LOCK_WAIT: Duration = Duration::from_secs(20);
const RETRY_EVERY: Duration = Duration::from_millis(250);
const DELETE_IF_OWNER: &str =
    "if redis.call('GET', KEYS[1]) == ARGV[1] then return redis.call('DEL', KEYS[1]) end return 0";

#[must_use]
pub struct Lock {
    key: String,
    token: String,
}

pub async fn acquire_user_lock(ctx: &Ctx, user_id: i64, lock_name: &str, ttl: Option<i64>) -> Option<Lock> {
    let lock = Lock {
        key: ctx.app.redis.key(&format!("lock:{user_id}:{lock_name}")),
        token: format!("{:016x}", rand::random::<u64>()),
    };
    let Some(mut conn) = ctx.app.redis.get().await else {
        return Some(lock);
    };
    let seconds = ttl.unwrap_or(ctx.app.config.lock_ttl_seconds);
    let result: redis::RedisResult<Option<String>> = redis::cmd("SET")
        .arg(&lock.key)
        .arg(&lock.token)
        .arg("NX")
        .arg("EX")
        .arg(seconds)
        .query_async(&mut conn)
        .await;
    match result {
        Ok(set) => set.map(|_| lock),
        Err(err) => {
            tracing::warn!("Redis acquire_user_lock({user_id}, {lock_name}): {err}");
            Some(lock)
        }
    }
}

pub async fn release_user_lock(ctx: &Ctx, lock: Lock) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let result: redis::RedisResult<()> = redis::cmd("EVAL")
        .arg(DELETE_IF_OWNER)
        .arg(1)
        .arg(&lock.key)
        .arg(&lock.token)
        .query_async(&mut conn)
        .await;
    if let Err(err) = result {
        tracing::warn!("Redis release_user_lock({}): {err}", lock.key);
    }
}

/// Renewals and upgrades read the panel user and write it back, so they run one after another
/// for each service. `None`: another change still holds the lock after the wait.
pub async fn with_service_lock<T>(
    ctx: &Ctx,
    service_code: i64,
    change: impl Future<Output = T>,
) -> Option<T> {
    let started = Instant::now();
    let lock = loop {
        if let Some(lock) = acquire_user_lock(ctx, service_code, SERVICE_LOCK, Some(CHANGE_TTL_SECONDS)).await
        {
            break lock;
        }
        if started.elapsed() >= SERVICE_LOCK_WAIT {
            return None;
        }
        tokio::time::sleep(RETRY_EVERY).await;
    };
    let result = change.await;
    release_user_lock(ctx, lock).await;
    Some(result)
}

/// `None`: another change of this reseller account is running.
pub async fn with_reseller_account_lock<T>(
    ctx: &Ctx,
    account_code: i64,
    change: impl Future<Output = T>,
) -> Option<T> {
    let lock = acquire_user_lock(ctx, account_code, RESELLER_ACCOUNT_LOCK, Some(CHANGE_TTL_SECONDS)).await?;
    let result = change.await;
    release_user_lock(ctx, lock).await;
    Some(result)
}
