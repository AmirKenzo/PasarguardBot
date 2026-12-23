use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use pgb_core::i18n::{I18n, current_language, fill};
use rand::seq::IndexedRandom;

use super::{Middleware, MiddlewareContext, StopPipeline};
use crate::framework::AnyEvent;

pub const SPAM_BLOCK_SECONDS: i64 = 10;
pub const MIN_MESSAGE_INTERVAL: f64 = 0.8;

#[derive(Default)]
struct AntispamState {
    last_message_time: HashMap<i64, f64>,
    last_event_id: HashMap<i64, i64>,
    blocked_until: HashMap<i64, f64>,
    spam_events: HashMap<String, f64>,
    last_prune: f64,
}

const SPAM_EVENT_KEEP_SECONDS: f64 = 60.0;
// Per-user entries only matter for a few seconds; drop users idle longer than this.
const IDLE_PRUNE_SECONDS: f64 = 600.0;
const PRUNE_EVERY_SECONDS: f64 = 60.0;

impl AntispamState {
    fn prune_idle_users(&mut self, now: f64) {
        if now - self.last_prune < PRUNE_EVERY_SECONDS {
            return;
        }
        self.last_prune = now;
        let idle: Vec<i64> = self
            .last_message_time
            .iter()
            .filter(|(user_id, at)| {
                now - **at > IDLE_PRUNE_SECONDS
                    && self.blocked_until.get(user_id).copied().unwrap_or(0.0) <= now
            })
            .map(|(user_id, _)| *user_id)
            .collect();
        for user_id in idle {
            self.last_message_time.remove(&user_id);
            self.last_event_id.remove(&user_id);
            self.blocked_until.remove(&user_id);
        }
        self.blocked_until
            .retain(|_, until| now - *until <= IDLE_PRUNE_SECONDS);
        self.spam_events
            .retain(|_, at| now - *at <= SPAM_EVENT_KEEP_SECONDS);
    }
}

static STATE: LazyLock<Mutex<AntispamState>> = LazyLock::new(Mutex::default);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntispamAction {
    Allow,
    AllowSameEvent,
    Block,
    Spam,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntispamResult {
    pub action: AntispamAction,
    pub notify_message: Option<String>,
}

impl AntispamResult {
    fn of(action: AntispamAction) -> Self {
        Self {
            action,
            notify_message: None,
        }
    }
}

pub fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
}

fn spam_event_key(user_id: i64, event_id: i64) -> String {
    format!("{user_id}_{event_id}")
}

pub fn check_antispam(
    is_admin: bool,
    user_id: i64,
    event_id: Option<i64>,
    now: f64,
    block_seconds: i64,
    min_interval: f64,
) -> AntispamResult {
    if is_admin {
        return AntispamResult::of(AntispamAction::Allow);
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.prune_idle_users(now);
    if let Some(event_id) = event_id
        && state.spam_events.contains_key(&spam_event_key(user_id, event_id))
    {
        return AntispamResult::of(AntispamAction::Block);
    }
    if state.blocked_until.get(&user_id).copied().unwrap_or(0.0) > now {
        return AntispamResult::of(AntispamAction::Block);
    }
    if event_id.is_some() && state.last_event_id.get(&user_id).copied() == event_id {
        return AntispamResult::of(AntispamAction::AllowSameEvent);
    }
    let last_time = state.last_message_time.get(&user_id).copied().unwrap_or(0.0);
    if last_time > 0.0 && (now - last_time) < min_interval {
        state.blocked_until.insert(user_id, now + block_seconds as f64);
        if let Some(event_id) = event_id {
            state.spam_events.insert(spam_event_key(user_id, event_id), now);
            state
                .spam_events
                .retain(|_, at| now - *at <= SPAM_EVENT_KEEP_SECONDS);
        }
        let texts: Vec<String> = I18n::global()
            .namespace("antispam", Some(current_language()))
            .into_values()
            .collect();
        let message = texts
            .choose(&mut rand::rng())
            .map(|text| fill(text, &[("seconds_block", &block_seconds)]));
        return AntispamResult {
            action: AntispamAction::Spam,
            notify_message: message,
        };
    }
    state.last_message_time.insert(user_id, now);
    if let Some(event_id) = event_id {
        state.last_event_id.insert(user_id, event_id);
    }
    AntispamResult::of(AntispamAction::Allow)
}

pub struct AntifloodMiddleware;

#[async_trait]
impl Middleware for AntifloodMiddleware {
    fn name(&self) -> &'static str {
        "antiflood"
    }

    fn priority(&self) -> i32 {
        40
    }

    fn applies(&self, ctx: &MiddlewareContext) -> bool {
        if ctx.is_admin || ctx.user_id.unwrap_or_default() == 0 {
            return false;
        }
        if matches!(&ctx.event, AnyEvent::Message(message) if message.replayed()) {
            return false;
        }
        !(ctx.is_newmessage() && (ctx.is_channel || !ctx.is_private))
    }

    async fn before(&self, ctx: &mut MiddlewareContext) -> anyhow::Result<()> {
        enforce_antiflood(ctx).await
    }
}

pub async fn enforce_antiflood(ctx: &MiddlewareContext) -> anyhow::Result<()> {
    let user_id = ctx.user_id.unwrap_or_default();
    let result = check_antispam(
        ctx.is_admin,
        user_id,
        ctx.event_id,
        now_seconds(),
        SPAM_BLOCK_SECONDS,
        MIN_MESSAGE_INTERVAL,
    );
    if matches!(
        result.action,
        AntispamAction::Allow | AntispamAction::AllowSameEvent
    ) {
        return Ok(());
    }
    if result.action == AntispamAction::Spam
        && let Some(message) = result.notify_message
    {
        let sent = match &ctx.event {
            AnyEvent::Callback(event) => event.answer_alert(message).await,
            AnyEvent::Message(event) => event.reply(message).await.map(drop),
            _ => Ok(()),
        };
        let _ = sent;
    }
    Err(StopPipeline.into())
}
