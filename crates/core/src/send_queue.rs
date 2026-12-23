use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::Config;
use crate::redis::RedisClient;
use crate::time::now_f64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Button {
    Url {
        text: String,
        url: String,
        #[serde(skip_serializing_if = "Option::is_none", default)]
        style: Option<ButtonStyle>,
    },
    Callback {
        text: String,
        data: String,
        #[serde(skip_serializing_if = "Option::is_none", default)]
        style: Option<ButtonStyle>,
    },
    WebView {
        text: String,
        url: String,
        #[serde(skip_serializing_if = "Option::is_none", default)]
        style: Option<ButtonStyle>,
    },
    Copy {
        text: String,
        copy_text: String,
        #[serde(skip_serializing_if = "Option::is_none", default)]
        style: Option<ButtonStyle>,
    },
}

impl Button {
    pub fn url(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self::Url {
            text: text.into(),
            url: url.into(),
            style: None,
        }
    }

    pub fn callback(text: impl Into<String>, data: &[u8]) -> Self {
        Self::Callback {
            text: text.into(),
            data: crate::encoding::b64_encode(data),
            style: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ButtonStyle {
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub bg_primary: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub bg_danger: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub bg_success: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub icon: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Entity(i64),
    LogType(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outgoing {
    pub message: String,
    pub parse_mode: Option<String>,
    pub buttons: Option<Vec<Vec<Button>>>,
    pub link_preview: Option<bool>,
    pub reply_to: Option<i64>,
    pub file: Option<String>,
}

impl Outgoing {
    pub fn text(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn html(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            parse_mode: Some("html".into()),
            ..Self::default()
        }
    }

    pub fn markdown(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            parse_mode: Some("md".into()),
            ..Self::default()
        }
    }

    pub fn with_buttons(mut self, rows: Vec<Vec<Button>>) -> Self {
        self.buttons = if rows.is_empty() { None } else { Some(rows) };
        self
    }
}

pub fn build_job(target: &Target, outgoing: &Outgoing, enqueued_at: f64) -> Value {
    let mut kwargs = Map::new();
    if let Some(file) = &outgoing.file {
        kwargs.insert("file".into(), Value::String(file.clone()));
    }
    if outgoing.file.is_some() {
        kwargs.insert("caption".into(), Value::String(outgoing.message.clone()));
    } else {
        kwargs.insert("message".into(), Value::String(outgoing.message.clone()));
    }
    if let Some(mode) = &outgoing.parse_mode {
        kwargs.insert("parse_mode".into(), Value::String(mode.clone()));
    }
    if let Some(rows) = &outgoing.buttons {
        kwargs.insert(
            "buttons".into(),
            serde_json::to_value(rows).unwrap_or(Value::Null),
        );
    }
    if let Some(preview) = outgoing.link_preview {
        kwargs.insert("link_preview".into(), Value::Bool(preview));
    }
    if let Some(reply_to) = outgoing.reply_to {
        kwargs.insert("reply_to".into(), Value::from(reply_to));
    }

    let mut job = Map::new();
    job.insert("v".into(), Value::from(1));
    job.insert("enqueued_at".into(), Value::from(enqueued_at));
    match target {
        Target::LogType(log_type) => {
            job.insert("log_type".into(), Value::String(log_type.clone()));
        }
        Target::Entity(entity) => {
            kwargs.insert("entity".into(), Value::from(*entity));
        }
    }
    job.insert("kwargs".into(), Value::Object(kwargs));
    Value::Object(job)
}

#[derive(Debug, thiserror::Error)]
pub enum EnqueueError {
    #[error("send queue unavailable")]
    Unavailable,
    #[error("redis error: {0}")]
    Redis(#[from] redis::RedisError),
}

#[derive(Clone)]
pub struct SendQueue {
    redis: RedisClient,
    enabled: bool,
    max_len: i64,
}

impl SendQueue {
    pub fn new(config: &Config, redis: RedisClient) -> Self {
        Self {
            redis,
            enabled: config.send_queue_enabled,
            max_len: config.send_queue_max_len.max(1),
        }
    }

    pub fn key(&self) -> String {
        self.redis.key("send_queue")
    }

    pub async fn enqueue(&self, target: Target, outgoing: Outgoing) -> Result<(), EnqueueError> {
        if !self.enabled {
            return Err(EnqueueError::Unavailable);
        }
        let Some(mut conn) = self.redis.get().await else {
            return Err(EnqueueError::Unavailable);
        };
        let payload = build_job(&target, &outgoing, now_f64()).to_string();
        let key = self.key();
        redis::pipe()
            .lpush(&key, payload)
            .ignore()
            .ltrim(&key, 0, (self.max_len - 1) as isize)
            .ignore()
            .query_async::<()>(&mut conn)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn jobs_have_the_shape_python_stores() {
        let styled = Button::Copy {
            text: "Copy".into(),
            copy_text: "123".into(),
            style: Some(ButtonStyle {
                bg_primary: true,
                icon: Some(5),
                ..ButtonStyle::default()
            }),
        };
        let rows = vec![vec![Button::callback("Go", b"a:1"), styled]];
        let mut outgoing = Outgoing::markdown("hi").with_buttons(rows.clone());
        outgoing.reply_to = Some(9);
        let job = build_job(&Target::LogType("buy".into()), &outgoing, 1.5);
        let buttons = json!([[
            {"type": "callback", "text": "Go", "data": "YTox"},
            {"type": "copy", "text": "Copy", "copy_text": "123", "style": {"bg_primary": true, "icon": 5}}
        ]]);
        assert_eq!(
            job,
            json!({
                "v": 1, "enqueued_at": 1.5, "log_type": "buy",
                "kwargs": {"message": "hi", "parse_mode": "md", "reply_to": 9, "buttons": buttons}
            })
        );
        let read: Vec<Vec<Button>> = serde_json::from_value(buttons).unwrap();
        assert_eq!(read, rows);

        let job = build_job(&Target::Entity(-100), &Outgoing::text("x"), 1.0);
        assert_eq!(job["kwargs"], json!({"message": "x", "entity": -100}));
    }

    #[tokio::test]
    async fn the_queue_keeps_the_newest_jobs() {
        let Ok(url) = std::env::var("TEST_REDIS_URL") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let env = [
            ("API_ID", "1"),
            ("API_HASH", "hash"),
            ("BOT_TOKEN", "77:token"),
            ("ADMIN_ID", "5"),
            ("SQLALCHEMY_DATABASE_URL", "mysql://a/b"),
            ("REDIS_URL", &url),
            ("REDIS_NAMESPACE_PREFIX", "pgb-core-test"),
            ("SEND_QUEUE_ENABLED", "true"),
            ("SEND_QUEUE_MAX_LEN", "2"),
        ];
        let config = Config::load_from(dir.path(), env.map(|(k, v)| (k.to_string(), v.to_string()))).unwrap();
        let redis = RedisClient::new(&config);
        let queue = SendQueue::new(&config, redis.clone());
        let mut conn = redis.get().await.unwrap();
        redis::cmd("DEL")
            .arg(queue.key())
            .exec_async(&mut conn)
            .await
            .unwrap();
        for text in ["lost", "one", "two"] {
            queue
                .enqueue(Target::Entity(1), Outgoing::text(text))
                .await
                .unwrap();
        }
        let jobs: Vec<String> = redis::cmd("LRANGE")
            .arg("pgb-core-test:send_queue")
            .arg(0)
            .arg(-1)
            .query_async(&mut conn)
            .await
            .unwrap();
        redis::cmd("DEL")
            .arg(queue.key())
            .exec_async(&mut conn)
            .await
            .unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs[0].contains("two") && jobs[1].contains("one"));
    }
}
