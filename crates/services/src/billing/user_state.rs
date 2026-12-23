use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use pgb_domain::pyfmt::{float_repr, json_dumps_unicode};
use serde_json::Value;

use crate::Ctx;

pub const STEP_FIELD: &str = "_current";

// Every filter of one update asks for the step; the cache keeps that to one Redis call.
const STEP_LOCAL_TTL: Duration = Duration::from_millis(1500);
const STEP_LOCAL_MAX: usize = 10_000;

type StepCache = HashMap<i64, (Instant, Option<String>)>;

fn step_local() -> &'static Mutex<StepCache> {
    static CACHE: OnceLock<Mutex<StepCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn invalidate_step_local(user_id: i64) {
    if let Ok(mut cache) = step_local().lock() {
        cache.remove(&user_id);
    }
}

fn get_step_local(user_id: i64) -> Option<Option<String>> {
    let mut cache = step_local().lock().ok()?;
    let (at, value) = cache.get(&user_id)?;
    if at.elapsed() > STEP_LOCAL_TTL {
        cache.remove(&user_id);
        return None;
    }
    Some(value.clone())
}

fn set_step_local(user_id: i64, value: Option<String>) {
    let Ok(mut cache) = step_local().lock() else {
        return;
    };
    cache.insert(user_id, (Instant::now(), value));
    if cache.len() > STEP_LOCAL_MAX {
        cache.retain(|_, (at, _)| at.elapsed() <= STEP_LOCAL_TTL);
    }
}

pub fn state_key(ctx: &Ctx, user_id: i64) -> String {
    ctx.app.redis.key(&format!("user:{user_id}"))
}

pub fn cache_key(ctx: &Ctx, key: &str) -> String {
    ctx.app.redis.key(&format!("cache:{key}"))
}

pub fn serialize(value: &Value) -> String {
    match value {
        Value::Object(_) | Value::Array(_) => json_dumps_unicode(value),
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(number) => match number.as_f64() {
            Some(float) if number.is_f64() => float_repr(float),
            _ => number.to_string(),
        },
    }
}

pub fn deserialize(raw: String) -> Value {
    let starts_json = raw
        .trim_start()
        .chars()
        .next()
        .is_some_and(|c| c == '{' || c == '[');
    if raw.is_empty() || !starts_json {
        return Value::String(raw);
    }
    serde_json::from_str(&raw).unwrap_or(Value::String(raw))
}

fn py_list<S: AsRef<str>>(items: &[S]) -> String {
    let inner: Vec<String> = items.iter().map(|item| format!("'{}'", item.as_ref())).collect();
    format!("[{}]", inner.join(", "))
}

fn value_text(value: Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text),
        other => Some(serialize(&other)),
    }
}

pub async fn set_step(ctx: &Ctx, user_id: i64, step: &str) {
    set_step_ttl(ctx, user_id, step, None).await;
}

pub async fn set_step_ttl(ctx: &Ctx, user_id: i64, step: &str, ttl: Option<i64>) {
    if step.is_empty() {
        clear_step(ctx, user_id).await;
        return;
    }
    set_data_many(
        ctx,
        user_id,
        &[(STEP_FIELD, Value::String(step.to_string()))],
        ttl,
    )
    .await;
    set_step_local(user_id, Some(step.to_string()));
    tracing::info!("[REDIS] step save user_id={user_id} step={step}");
}

pub async fn get_step(ctx: &Ctx, user_id: i64) -> Option<String> {
    if let Some(cached) = get_step_local(user_id) {
        return cached;
    }
    let step = value_text(get_data(ctx, user_id, STEP_FIELD).await);
    set_step_local(user_id, step.clone());
    step
}

pub async fn clear_step(ctx: &Ctx, user_id: i64) {
    let previous = get_step(ctx, user_id).await;
    delete_data(ctx, user_id, STEP_FIELD).await;
    invalidate_step_local(user_id);
    if let Some(previous) = previous {
        tracing::info!("[REDIS] step clear user_id={user_id} was={previous}");
    }
}

pub async fn set_data(ctx: &Ctx, user_id: i64, key: &str, value: impl Into<Value>) {
    set_data_many(ctx, user_id, &[(key, value.into())], None).await;
}

pub async fn set_data_ttl(ctx: &Ctx, user_id: i64, key: &str, value: impl Into<Value>, ttl: Option<i64>) {
    set_data_many(ctx, user_id, &[(key, value.into())], ttl).await;
}

pub async fn set_data_many(ctx: &Ctx, user_id: i64, values: &[(&str, Value)], ttl: Option<i64>) {
    if values.is_empty() {
        return;
    }
    let keys: Vec<&str> = values.iter().map(|(key, _)| *key).collect();
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let hash_key = state_key(ctx, user_id);
    let mut hset = redis::cmd("HSET");
    hset.arg(&hash_key);
    for (key, value) in values {
        hset.arg(*key).arg(serialize(value));
    }
    let result: redis::RedisResult<()> = async {
        hset.query_async::<()>(&mut conn).await?;
        let seconds = ttl.unwrap_or(ctx.app.config.state_ttl_seconds);
        if seconds > 0 {
            redis::cmd("EXPIRE")
                .arg(&hash_key)
                .arg(seconds)
                .query_async::<()>(&mut conn)
                .await?;
        }
        Ok(())
    }
    .await;
    if let Err(err) = result {
        tracing::warn!("Redis set_data_many({user_id}, {}): {err}", py_list(&keys));
    }
}

pub async fn get_data(ctx: &Ctx, user_id: i64, key: &str) -> Value {
    get_data_many(ctx, user_id, &[key])
        .await
        .remove(key)
        .unwrap_or(Value::Null)
}

pub async fn get_data_many(ctx: &Ctx, user_id: i64, keys: &[&str]) -> HashMap<String, Value> {
    let empty = || keys.iter().map(|k| (k.to_string(), Value::Null)).collect();
    if keys.is_empty() {
        return HashMap::new();
    }
    let Some(mut conn) = ctx.app.redis.get().await else {
        return empty();
    };
    let result: redis::RedisResult<Vec<Option<String>>> = redis::cmd("HMGET")
        .arg(state_key(ctx, user_id))
        .arg(keys)
        .query_async(&mut conn)
        .await;
    match result {
        Ok(values) => keys
            .iter()
            .zip(values)
            .map(|(key, raw)| (key.to_string(), raw.map_or(Value::Null, deserialize)))
            .collect(),
        Err(err) => {
            tracing::warn!("Redis get_data_many({user_id}, {}): {err}", py_list(keys));
            empty()
        }
    }
}

pub async fn delete_data(ctx: &Ctx, user_id: i64, key: &str) {
    delete_data_many(ctx, user_id, &[key]).await;
}

pub async fn delete_data_many(ctx: &Ctx, user_id: i64, keys: &[&str]) {
    if keys.is_empty() {
        return;
    }
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let result: redis::RedisResult<()> = redis::cmd("HDEL")
        .arg(state_key(ctx, user_id))
        .arg(keys)
        .query_async(&mut conn)
        .await;
    if let Err(err) = result {
        tracing::warn!("Redis delete_data_many({user_id}, {}): {err}", py_list(keys));
    }
}

pub async fn clear_user(ctx: &Ctx, user_id: i64) {
    let previous = get_step(ctx, user_id).await;
    let Some(mut conn) = ctx.app.redis.get().await else {
        invalidate_step_local(user_id);
        return;
    };
    let result: redis::RedisResult<()> = redis::cmd("DEL")
        .arg(state_key(ctx, user_id))
        .query_async(&mut conn)
        .await;
    match result {
        Ok(()) => {
            invalidate_step_local(user_id);
            if let Some(previous) = previous {
                tracing::info!("[REDIS] step clear (full) user_id={user_id} was={previous}");
            }
        }
        Err(err) => tracing::warn!("Redis clear_user({user_id}): {err}"),
    }
}

pub async fn get_all_user_state(ctx: &Ctx, user_id: i64) -> HashMap<String, Value> {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return HashMap::new();
    };
    let result: redis::RedisResult<Vec<(String, String)>> = redis::cmd("HGETALL")
        .arg(state_key(ctx, user_id))
        .query_async(&mut conn)
        .await;
    match result {
        Ok(pairs) => pairs
            .into_iter()
            .map(|(field, raw)| (field, deserialize(raw)))
            .collect(),
        Err(err) => {
            tracing::warn!("Redis get_user_state({user_id}): {err}");
            HashMap::new()
        }
    }
}

pub async fn get_app_cache(ctx: &Ctx, key: &str) -> Option<String> {
    let mut conn = ctx.app.redis.get().await?;
    let result: redis::RedisResult<Option<String>> = redis::cmd("GET")
        .arg(cache_key(ctx, key))
        .query_async(&mut conn)
        .await;
    result.unwrap_or_else(|err| {
        tracing::warn!("Redis get_app_cache({key}): {err}");
        None
    })
}

pub async fn set_app_cache(ctx: &Ctx, key: &str, value: &str, ttl_seconds: i64) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let mut cmd = redis::cmd("SET");
    cmd.arg(cache_key(ctx, key)).arg(value);
    if ttl_seconds > 0 {
        cmd.arg("EX").arg(ttl_seconds);
    }
    if let Err(err) = cmd.query_async::<()>(&mut conn).await {
        tracing::warn!("Redis set_app_cache({key}): {err}");
    }
}

pub async fn delete_app_cache(ctx: &Ctx, key: &str) {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return;
    };
    let result: redis::RedisResult<()> = redis::cmd("DEL")
        .arg(cache_key(ctx, key))
        .query_async(&mut conn)
        .await;
    if let Err(err) = result {
        tracing::warn!("Redis delete_app_cache({key}): {err}");
    }
}
