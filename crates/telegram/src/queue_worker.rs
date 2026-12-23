use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use pgb_core::send_queue::{Outgoing, Target, build_job};
use pgb_core::time::now_f64;
use pgb_core::{Config, Db, Dialect, RedisClient};
use serde_json::{Map, Value};
use sqlx::Row;
use tokio_util::sync::CancellationToken;

use crate::buttons::{self, InlineKeyboard};
use crate::client::{FileMessage, FileSource, RichMessage, TelegramClient, TextMessage};
use crate::error::TgError;
use crate::format::{ParseMode, pystr, rich};

const LOG_TAG: &str = "REDIS";
const MAX_FLOOD_ATTEMPTS: i64 = 3;
const POP_WINDOW: Duration = Duration::from_secs(2);
const POP_POLL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogDestination {
    pub chat_id: i64,
    pub topic_id: Option<i64>,
}

#[async_trait]
pub trait QueueStore: Send + Sync {
    async fn log_destination(&self, log_type: &str) -> anyhow::Result<Option<LogDestination>>;
    async fn set_user_status(&self, user_id: i64, status: &str) -> anyhow::Result<()>;
}

pub enum Popped {
    Unavailable,
    Empty,
    Item(String),
}

#[async_trait]
pub trait QueueRedis: Send + Sync {
    async fn pop(&self, key: &str, window: Duration) -> anyhow::Result<Popped>;
    async fn push_newest(&self, key: &str, payload: &str, max_len: i64) -> anyhow::Result<bool>;
    async fn push_oldest(&self, key: &str, payload: &str, max_len: i64) -> anyhow::Result<bool>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum SendRequest {
    Text { chat: i64, message: TextMessage },
    File { chat: i64, message: FileMessage },
    Rich { chat: i64, message: RichMessage },
}

#[async_trait]
pub trait Transport: Send + Sync {
    async fn send(&self, request: &SendRequest) -> Result<(), TgError>;
}

#[async_trait]
impl Transport for TelegramClient {
    async fn send(&self, request: &SendRequest) -> Result<(), TgError> {
        match request {
            SendRequest::Text { chat, message } => self.send_message(*chat, message).await,
            SendRequest::File { chat, message } => self.send_file(*chat, message).await,
            SendRequest::Rich { chat, message } => self.send_rich(*chat, message).await,
        }
        .map(|_| ())
    }
}

#[derive(Debug, Clone)]
pub struct WorkerSettings {
    pub key: String,
    pub delay: Duration,
    pub max_len: i64,
    pub log_channel: Option<i64>,
}

impl WorkerSettings {
    pub fn from_config(config: &Config, redis: &RedisClient) -> Self {
        Self {
            key: redis.key("send_queue"),
            delay: Duration::from_secs_f64(config.send_queue_delay_sec.max(0.0)),
            max_len: config.send_queue_max_len.max(1),
            log_channel: config.log_channel,
        }
    }
}

#[derive(Clone)]
pub struct QueueWorker {
    transport: Arc<dyn Transport>,
    store: Arc<dyn QueueStore>,
    redis: Arc<dyn QueueRedis>,
    settings: WorkerSettings,
}

impl QueueWorker {
    pub fn new(
        transport: Arc<dyn Transport>,
        store: Arc<dyn QueueStore>,
        redis: Arc<dyn QueueRedis>,
        settings: WorkerSettings,
    ) -> Self {
        Self {
            transport,
            store,
            redis,
            settings,
        }
    }

    pub fn from_context(client: TelegramClient, config: &Config, db: Db, redis: RedisClient) -> Self {
        let settings = WorkerSettings::from_config(config, &redis);
        Self::new(
            Arc::new(client),
            Arc::new(DbQueueStore::new(db)),
            Arc::new(RedisQueue(redis)),
            settings,
        )
    }

    pub async fn deliver_direct(&self, target: &Target, outgoing: &Outgoing) {
        let job = build_job(target, outgoing, now_f64());
        self.deliver(&job).await;
    }

    pub async fn run(&self, stop: CancellationToken) {
        let key = self.settings.key.clone();
        let delay = self.settings.delay;
        tracing::info!(
            "{LOG_TAG} send_queue worker | key={key} delay={:.2}s",
            delay.as_secs_f64()
        );
        while !stop.is_cancelled() {
            let raw = match self.redis.pop(&key, POP_WINDOW).await {
                Ok(Popped::Unavailable) => {
                    wait_or_stop(&stop, Duration::from_secs(2)).await;
                    continue;
                }
                Ok(Popped::Empty) => continue,
                Ok(Popped::Item(raw)) => raw,
                Err(e) => {
                    tracing::warn!("{LOG_TAG} send_queue brpop: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
            };
            let Ok(job) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            if job.is_object() {
                if let Some(not_before) = job.get("not_before").and_then(number)
                    && not_before > now_f64()
                {
                    let payload = job.to_string();
                    if let Err(e) = self
                        .redis
                        .push_oldest(&key, &payload, self.settings.max_len)
                        .await
                    {
                        tracing::warn!("{LOG_TAG} send_queue defer push: {e}");
                    }
                    let wait = (not_before - now_f64()).clamp(0.05, 1.0);
                    wait_or_stop(&stop, Duration::from_secs_f64(wait)).await;
                    continue;
                }
                self.deliver(&job).await;
            }
            if !delay.is_zero() && !stop.is_cancelled() {
                wait_or_stop(&stop, delay).await;
            }
        }
        tracing::info!("{LOG_TAG} send_queue worker stopped");
    }

    pub async fn deliver(&self, job: &Value) {
        let mut kwargs = match job.get("kwargs") {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        };
        if let Err(e) = self.deliver_inner(job, &mut kwargs).await {
            tracing::error!(
                "{LOG_TAG} send_queue send failed | entity={} err={}",
                py_repr(kwargs.get("entity")),
                e
            );
        }
    }

    async fn deliver_inner(&self, job: &Value, kwargs: &mut Map<String, Value>) -> anyhow::Result<()> {
        let log_type = job.get("log_type").filter(|v| truthy(v));
        if let Some(log_type) = log_type {
            let log_type = py_str(log_type);
            if !self.resolve_log_entity(&log_type, kwargs).await? {
                tracing::debug!("No log channel for {log_type} — skip");
                return Ok(());
            }
        } else if kwargs.get("entity").is_none_or(Value::is_null) {
            tracing::error!("send_queue job missing entity");
            return Ok(());
        }

        let request = build_request(kwargs).map_err(|e| anyhow::anyhow!("{}: {e}", e.kind()))?;
        match self.transport.send(&request).await {
            Ok(()) => {
                tracing::info!("{LOG_TAG} send_queue | {}", job_summary(job, kwargs));
            }
            Err(TgError::FloodWait { seconds }) => {
                let attempts = flood_attempts(job) + 1;
                tracing::info!(
                    "{LOG_TAG} send_queue FloodWait {seconds}s | entity={} attempt={attempts}/{MAX_FLOOD_ATTEMPTS} — requeue",
                    py_repr(kwargs.get("entity"))
                );
                if attempts >= MAX_FLOOD_ATTEMPTS {
                    tracing::error!(
                        "{LOG_TAG} send_queue FloodWait exhausted | entity={}",
                        py_repr(kwargs.get("entity"))
                    );
                    return Ok(());
                }
                self.requeue(job, f64::from(seconds) + 1.0).await;
            }
            Err(TgError::InputUserDeactivated) => {
                if let Some(entity) = entity_of(kwargs) {
                    self.store.set_user_status(entity, "DeleteAccount").await?;
                }
            }
            Err(TgError::UserIsBlocked) => {
                if let Some(entity) = entity_of(kwargs) {
                    self.store.set_user_status(entity, "BlockedBot").await?;
                }
            }
            Err(e) => return Err(anyhow::anyhow!("{}: {e}", e.kind())),
        }
        Ok(())
    }

    async fn resolve_log_entity(
        &self,
        log_type: &str,
        kwargs: &mut Map<String, Value>,
    ) -> anyhow::Result<bool> {
        if let Some(dest) = self.store.log_destination(log_type).await? {
            kwargs.insert("entity".into(), Value::from(dest.chat_id));
            if let Some(topic) = dest.topic_id.filter(|&t| t != 0)
                && !kwargs.contains_key("reply_to")
            {
                kwargs.insert("reply_to".into(), Value::from(topic));
            }
            return Ok(true);
        }
        if let Some(channel) = self.settings.log_channel {
            kwargs.insert("entity".into(), Value::from(channel));
            return Ok(true);
        }
        Ok(false)
    }

    async fn requeue(&self, job: &Value, delay_seconds: f64) {
        let mut job = match job {
            Value::Object(map) => map.clone(),
            _ => Map::new(),
        };
        job.insert(
            "not_before".into(),
            Value::from(now_f64() + delay_seconds.max(0.0)),
        );
        let attempts = job.get("flood_attempts").and_then(number).map_or(0, |v| v as i64);
        job.insert("flood_attempts".into(), Value::from(attempts + 1));
        let payload = Value::Object(job).to_string();
        if let Err(e) = self
            .redis
            .push_newest(&self.settings.key, &payload, self.settings.max_len)
            .await
        {
            tracing::warn!("send_queue requeue failed: {e}");
        }
    }
}

async fn wait_or_stop(stop: &CancellationToken, duration: Duration) {
    tokio::select! {
        _ = stop.cancelled() => {}
        _ = tokio::time::sleep(duration) => {}
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

fn py_repr(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "None".into(),
        Some(Value::String(s)) => format!("'{s}'"),
        Some(other) => py_str(other),
    }
}

fn flood_attempts(job: &Value) -> i64 {
    job.get("flood_attempts")
        .filter(|v| truthy(v))
        .and_then(number)
        .map_or(0, |v| v as i64)
}

fn entity_of(kwargs: &Map<String, Value>) -> Option<i64> {
    kwargs.get("entity").and_then(|v| py_int(v).ok())
}

fn job_summary(job: &Value, kwargs: &Map<String, Value>) -> String {
    let log_type = job
        .get("log_type")
        .filter(|v| truthy(v))
        .map_or_else(|| "-".to_string(), py_str);
    let mut parts = vec![
        format!("To={}", py_str(kwargs.get("entity").unwrap_or(&Value::Null))),
        format!("Type={log_type}"),
    ];
    if let Some(enqueued_at) = job.get("enqueued_at").and_then(number) {
        parts.push(format!("Queued={:.1}s", (now_f64() - enqueued_at).max(0.0)));
    }
    parts.join(" | ")
}

fn py_int(value: &Value) -> Result<i64, TgError> {
    let invalid = || TgError::Invalid(format!("invalid literal for int(): {}", py_repr(Some(value))));
    match value {
        Value::Bool(b) => Ok(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64))
            .ok_or_else(invalid),
        Value::String(s) => pystr::py_int_str(s).ok_or_else(invalid),
        _ => Err(invalid()),
    }
}

fn py_i32(value: &Value) -> Result<i32, TgError> {
    i32::try_from(py_int(value)?).map_err(|_| TgError::Invalid("message id out of range".into()))
}

fn optional_string(kwargs: &Map<String, Value>, key: &str) -> Result<Option<String>, TgError> {
    match kwargs.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(TgError::Invalid(format!("{key} must be a string"))),
    }
}

fn flag(kwargs: &Map<String, Value>, key: &str, default: bool) -> bool {
    match kwargs.get(key) {
        None | Some(Value::Null) => default,
        Some(v) => truthy(v),
    }
}

fn message_text(kwargs: &Map<String, Value>) -> String {
    ["message", "text", "caption"]
        .iter()
        .find_map(|k| kwargs.get(*k).filter(|v| !v.is_null()).map(py_str))
        .unwrap_or_default()
}

fn resolve_parse_mode(value: Option<&Value>, text: &str) -> Result<ParseMode, TgError> {
    let needs_custom = text.contains("](emoji/") || text.contains("tg://emoji?id=");
    match value {
        None | Some(Value::Null) => Ok(ParseMode::CustomMarkdown),
        _ if needs_custom => Ok(ParseMode::CustomMarkdown),
        Some(Value::String(mode)) => {
            let lower = mode.to_lowercase();
            if lower == "md" || lower == "markdown" {
                Ok(ParseMode::CustomMarkdown)
            } else {
                Ok(ParseMode::from_name(mode)?)
            }
        }
        Some(v) if !truthy(v) => Ok(ParseMode::Plain),
        Some(_) => Err(TgError::Invalid("Invalid parse mode type".into())),
    }
}

const TEXT_KEYS: &[&str] = &[
    "entity",
    "message",
    "parse_mode",
    "buttons",
    "link_preview",
    "reply_to",
    "force_document",
    "clear_draft",
    "silent",
    "background",
];
const FILE_KEYS: &[&str] = &[
    "entity",
    "file",
    "caption",
    "parse_mode",
    "buttons",
    "reply_to",
    "force_document",
    "clear_draft",
    "silent",
    "background",
];

pub fn build_request(kwargs: &Map<String, Value>) -> Result<SendRequest, TgError> {
    let keyboard: Option<InlineKeyboard> = match kwargs.get("buttons") {
        Some(value) => buttons::from_json(value)?,
        None => None,
    };
    let chat = py_int(kwargs.get("entity").unwrap_or(&Value::Null))?;
    let text = message_text(kwargs);
    let mode = kwargs.get("parse_mode");
    let reply_to = match kwargs.get("reply_to") {
        None | Some(Value::Null) => None,
        Some(v) => Some(py_i32(v)?),
    };

    if mode.and_then(Value::as_str) == Some("rich") {
        let markdown = rich::prepare_rich_markdown(&text)?;
        return Ok(SendRequest::Rich {
            chat,
            message: RichMessage {
                markdown,
                rtl: kwargs.get("rtl").is_none_or(truthy),
                noautolink: kwargs.get("noautolink").is_none_or(truthy),
                buttons: keyboard,
                reply_to,
            },
        });
    }

    let present: Vec<&str> = kwargs
        .iter()
        .filter(|(k, v)| !v.is_null() && !matches!(k.as_str(), "rtl" | "noautolink" | "text"))
        .map(|(k, _)| k.as_str())
        .collect();
    let parse_mode = resolve_parse_mode(mode.filter(|v| !v.is_null()), &text)?;
    let is_file = present.contains(&"file");
    let allowed = if is_file { FILE_KEYS } else { TEXT_KEYS };
    if let Some(unexpected) = present.iter().find(|k| !allowed.contains(k)) {
        return Err(TgError::Invalid(format!(
            "got an unexpected keyword argument '{unexpected}'"
        )));
    }
    let silent = flag(kwargs, "silent", false);
    let background = flag(kwargs, "background", false);
    let clear_draft = flag(kwargs, "clear_draft", false);

    if is_file {
        let file = optional_string(kwargs, "file")?.unwrap_or_default();
        return Ok(SendRequest::File {
            chat,
            message: FileMessage {
                file: FileSource::from_queue_value(&file)?,
                caption: optional_string(kwargs, "caption")?.unwrap_or_default(),
                parse_mode,
                buttons: keyboard,
                reply_to,
                force_document: flag(kwargs, "force_document", false),
                silent,
                background,
                clear_draft,
            },
        });
    }
    Ok(SendRequest::Text {
        chat,
        message: TextMessage {
            text: optional_string(kwargs, "message")?.unwrap_or_default(),
            parse_mode,
            buttons: keyboard,
            link_preview: flag(kwargs, "link_preview", true),
            reply_to,
            silent,
            background,
            clear_draft,
        },
    })
}

pub struct RedisQueue(pub RedisClient);

#[async_trait]
impl QueueRedis for RedisQueue {
    // Polls RPOP instead of BRPOP: the shared multiplexed connection must never block.
    async fn pop(&self, key: &str, window: Duration) -> anyhow::Result<Popped> {
        let Some(mut conn) = self.0.get().await else {
            return Ok(Popped::Unavailable);
        };
        let deadline = Instant::now() + window;
        loop {
            let item: Option<String> = redis::cmd("RPOP").arg(key).query_async(&mut conn).await?;
            if let Some(item) = item {
                return Ok(Popped::Item(item));
            }
            if Instant::now() >= deadline {
                return Ok(Popped::Empty);
            }
            tokio::time::sleep(POP_POLL).await;
        }
    }

    async fn push_newest(&self, key: &str, payload: &str, max_len: i64) -> anyhow::Result<bool> {
        let Some(mut conn) = self.0.get().await else {
            return Ok(false);
        };
        redis::pipe()
            .lpush(key, payload)
            .ignore()
            .ltrim(key, 0, (max_len.max(1) - 1) as isize)
            .ignore()
            .query_async::<()>(&mut conn)
            .await?;
        Ok(true)
    }

    async fn push_oldest(&self, key: &str, payload: &str, max_len: i64) -> anyhow::Result<bool> {
        let Some(mut conn) = self.0.get().await else {
            return Ok(false);
        };
        redis::pipe()
            .rpush(key, payload)
            .ignore()
            .ltrim(key, 0, (max_len.max(1) - 1) as isize)
            .ignore()
            .query_async::<()>(&mut conn)
            .await?;
        Ok(true)
    }
}

const DEST_CACHE_TTL: Duration = Duration::from_secs(60);

pub struct DbQueueStore {
    db: Db,
    cache: std::sync::Mutex<HashMap<String, (Instant, Option<LogDestination>)>>,
}

impl DbQueueStore {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            cache: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn user_table(&self) -> &'static str {
        match self.db.dialect() {
            Dialect::MySql => "`user`",
        }
    }
}

#[async_trait]
impl QueueStore for DbQueueStore {
    async fn log_destination(&self, log_type: &str) -> anyhow::Result<Option<LogDestination>> {
        if let Ok(cache) = self.cache.lock()
            && let Some((at, dest)) = cache.get(log_type)
            && at.elapsed() <= DEST_CACHE_TTL
        {
            return Ok(dest.clone());
        }
        let sql = self
            .db
            .sql("SELECT chat_id, topic_id FROM log_channels WHERE log_type = ? AND is_active = ?");
        let row = sqlx::query(&sql)
            .bind(log_type)
            .bind(true)
            .fetch_optional(self.db.pool())
            .await?;
        let dest = match row {
            Some(row) => Some(LogDestination {
                chat_id: row.try_get("chat_id")?,
                topic_id: row.try_get("topic_id")?,
            }),
            None => None,
        };
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(log_type.to_string(), (Instant::now(), dest.clone()));
        }
        Ok(dest)
    }

    async fn set_user_status(&self, user_id: i64, status: &str) -> anyhow::Result<()> {
        let table = self.user_table();
        let update = format!("UPDATE {table} SET status = ? WHERE id = ?");
        let updated = sqlx::query(&self.db.sql(&update))
            .bind(status)
            .bind(user_id)
            .execute(self.db.pool())
            .await?
            .rows_affected();
        if updated > 0 {
            return Ok(());
        }
        let exists = format!("SELECT id FROM {table} WHERE id = ?");
        if sqlx::query(&self.db.sql(&exists))
            .bind(user_id)
            .fetch_optional(self.db.pool())
            .await?
            .is_some()
        {
            return Ok(());
        }
        let insert = format!(
            "INSERT INTO {table} (id, status, amount, invite, tested, language) VALUES (?, ?, 0, 0, FALSE, 'fa')"
        );
        sqlx::query(&self.db.sql(&insert))
            .bind(user_id)
            .bind(status)
            .execute(self.db.pool())
            .await?;
        Ok(())
    }
}
