use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::handler::Handler;
use pgb_core::time::now_secs;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::{panels, services};
use pgb_panel::PanelType;
use pgb_panel::models::UserResponse;
use pgb_services::Ctx;
use pgb_services::billing::panel_tools::panel_client;
use pgb_services::lifecycle::panel_webhook_notifications_enabled;
use pgb_services::panels::webhooks::{remember_event, webhook_key};
use serde::Deserialize;

use super::handlers::{days_left_reached, usage_percent_reached, user_expired, user_limited};
use crate::auth::webhook::is_valid_secret;
use crate::error::{ApiResult, HttpError};
use crate::extract::PathParams;
use crate::models::router_models::WebhookResponse;
use crate::response::Json;
use crate::routing::Router;
use crate::state::ApiState;

const BODY_LIMIT: usize = 256 * 1024;

pub fn router() -> Router {
    Router::new().post(
        "/webhook/nx/{code}/{key}",
        handle_event.layer(DefaultBodyLimit::max(BODY_LIMIT)),
    )
}

#[derive(Debug, Deserialize)]
struct Event {
    event: String,
    #[serde(default)]
    data: EventData,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct EventData {
    user_id: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Notice {
    UsedUp,
    Expired,
    LowVolume { remaining: i64, percent: f64 },
    Expiring { seconds: i64 },
}

fn notice_for(event: &str, user: &UserResponse, now: i64) -> Option<Notice> {
    let limit = user.data_limit.unwrap_or(0);
    let used = user.used_traffic;
    let expire = user.expire.as_ref().map_or(0, |at| at.timestamp());
    match event {
        "user.quota_reached" if limit > 0 && used >= limit => Some(Notice::UsedUp),
        "user.quota_warning" if limit > 0 && used < limit => Some(Notice::LowVolume {
            remaining: limit - used,
            percent: used as f64 * 100.0 / limit as f64,
        }),
        "user.expired" if expire > 0 && expire <= now => Some(Notice::Expired),
        "user.expiring" if expire > now => Some(Notice::Expiring {
            seconds: expire - now,
        }),
        _ => None,
    }
}

async fn send(ctx: Ctx, service: Service, panel: Panels, notice: Notice) {
    let sent = match notice {
        Notice::UsedUp => user_limited::notify_used_up(&ctx, &service, &panel).await,
        Notice::Expired => user_expired::notify_expired(&ctx, &service, &panel).await,
        Notice::LowVolume { remaining, percent } => {
            usage_percent_reached::notify_low_volume(&ctx, &service, remaining, percent).await
        }
        Notice::Expiring { seconds } => days_left_reached::notify_days_left(&ctx, &service, seconds).await,
    };
    if let Err(err) = sent {
        tracing::error!("NX webhook notice for service {} failed: {err:#}", service.code);
    }
}

async fn handle_event(
    State(state): State<ApiState>,
    path: PathParams,
    body: Bytes,
) -> ApiResult<Json<WebhookResponse>> {
    let ctx = state.ctx();
    let forbidden = || HttpError::new(403, "Invalid webhook address");
    let code: i64 = path
        .get("code")
        .and_then(|code| code.parse().ok())
        .ok_or_else(forbidden)?;
    let expected = webhook_key(code).map_err(anyhow::Error::from)?;
    if !is_valid_secret(path.get("key"), Some(&expected)) {
        return Err(forbidden().into());
    }
    let event: Event =
        serde_json::from_slice(&body).map_err(|_| HttpError::new(400, "Invalid JSON payload"))?;
    let accepted = |message: &str| {
        Ok(Json(WebhookResponse {
            ok: true,
            message: message.to_string(),
        }))
    };
    let db = &ctx.app.db;
    let panel = panels::get_panel_by_code(db, code)
        .await?
        .filter(|panel| panel.kind() == PanelType::Nx)
        .ok_or_else(|| HttpError::new(404, "Panel not found"))?;
    remember_event(ctx, code, now_secs()).await;
    if !PanelType::Nx.webhook_events().contains(&event.event.as_str())
        || !panel_webhook_notifications_enabled(&panel)
    {
        return accepted("Ignored");
    }
    let Some(service) = services::get_by_panel_userid(db, code, event.data.user_id).await? else {
        return accepted("Ignored");
    };
    let user = match panel_client(&panel).get_user_by_id(event.data.user_id).await {
        Ok(user) => user,
        Err(err) if err.is_not_found() => return accepted("Ignored"),
        Err(err) => {
            tracing::warn!("NX webhook of panel {code} will be sent again: {err}");
            return Err(HttpError::new(503, "Panel is not reachable").into());
        }
    };
    let Some(notice) = notice_for(&event.event, &user, now_secs()) else {
        return accepted("Ignored");
    };
    tokio::spawn(send(ctx.clone(), service, panel, notice));
    accepted("Webhook received successfully")
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use pgb_core::{AppContext, config::Config};
    use pgb_domain::repo::{panels, secrets};
    use pgb_panel::models::{UserCreate, UserModify};
    use pgb_telegram::TelegramClient;
    use serde_json::json;
    use tower::ServiceExt;

    use super::*;

    const SCHEMA: &str = include_str!("../../../../migrate/tests/head_schema.sql");
    const DATABASE: &str = "pgb_api_test";
    const DAY: i64 = 86_400;

    fn env(name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    async fn app(root: &std::path::Path, database: &str, redis: &str) -> AppContext {
        let vars = [
            ("BOT_TOKEN", "1:test"),
            ("API_ID", "1"),
            ("API_HASH", "test"),
            ("ADMIN_ID", "1"),
            ("SEND_QUEUE_ENABLED", "true"),
            ("SQLALCHEMY_DATABASE_URL", database),
            ("REDIS_URL", redis),
            (
                "REDIS_NAMESPACE_PREFIX",
                &format!("test:{:016x}", rand::random::<u64>()),
            ),
        ]
        .map(|(key, value)| (key.to_string(), value.to_string()));
        AppContext::init(Config::load_from(root, vars).unwrap())
            .await
            .unwrap()
    }

    async fn sql(app: &AppContext, sql: &str) {
        sqlx::query(sql).execute(app.db.pool()).await.unwrap();
    }

    async fn post(state: &ApiState, path: &str, event: &str, user_id: i64) -> u16 {
        let body = json!({"v": 1, "id": 1, "event": event, "time": 1, "data": {"userId": user_id}});
        let request = Request::post(path)
            .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                1,
            ))))
            .body(Body::from(body.to_string()))
            .unwrap();
        let answer = crate::routes::app(state.clone()).oneshot(request).await.unwrap();
        answer.status().as_u16()
    }

    async fn queued(ctx: &Ctx) -> Vec<String> {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let mut conn = ctx.app.redis.get().await.unwrap();
        let key = ctx.app.send_queue.key();
        let jobs: Vec<String> = redis::cmd("LRANGE")
            .arg(&key)
            .arg(0)
            .arg(-1)
            .query_async(&mut conn)
            .await
            .unwrap();
        let _: () = redis::cmd("DEL").arg(&key).query_async(&mut conn).await.unwrap();
        jobs
    }

    #[tokio::test]
    async fn nx_events_notify_the_owner() {
        let names = [
            "TEST_DATABASE_URL",
            "TEST_REDIS_URL",
            "TEST_NX_PANEL_URL",
            "TEST_NX_PANEL_TOKEN",
        ];
        let [Some(database), Some(redis), Some(url), Some(token)] = names.map(env) else {
            eprintln!("skipped: {} are not set", names.join(", "));
            return;
        };
        let root = tempfile::tempdir().unwrap();
        let server = app(root.path(), &database, &redis).await;
        sql(&server, &format!("DROP DATABASE IF EXISTS {DATABASE}")).await;
        sql(
            &server,
            &format!("CREATE DATABASE {DATABASE} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
        )
        .await;
        let base = database.rsplit_once('/').unwrap().0;
        let app = app(root.path(), &format!("{base}/{DATABASE}"), &redis).await;
        let schema = SCHEMA.replace("\r\n", "\n");
        for statement in schema.split(";\n").filter(|part| !part.trim().is_empty()) {
            sql(&app, statement).await;
        }
        sql(&app, "INSERT INTO settings (id) VALUES (1)").await;
        secrets::ensure_secrets(&app.db).await.unwrap();
        let tg = TelegramClient::offline(&root.path().join("test.session")).unwrap();
        let ctx = Ctx::new(app, tg);
        let db = &ctx.app.db;
        for (code, name) in [(1, "first"), (2, "second")] {
            panels::add_panel(
                db,
                code,
                name,
                Some(true),
                url.trim_end_matches('/'),
                "-",
                "",
                &token,
                None,
                None,
                None,
                "api_key",
                PanelType::Nx,
            )
            .await
            .unwrap();
        }
        let panel = panels::get_panel_by_code(db, 2).await.unwrap().unwrap();
        let client = panel_client(&panel);
        let name = format!("bot-hook-{}", now_secs());
        let user = UserCreate {
            username: name.clone(),
            data_limit: Some(1 << 30),
            expire: Some((now_secs() + DAY / 2).into()),
            ..UserCreate::default()
        };
        let id = client.add_user(&user).await.unwrap().id;
        for (code, panel_code, panel_user, owner) in [(10, 1, id + 1_000_000, 500), (20, 2, id, 600)] {
            sql(
                &ctx.app,
                &format!(
                    "INSERT INTO services (code, username, enable, in_panel, panel_userid, id, warning, \
                     low_volume_notified, expire_notified, data_limit_reset_strategy, ip_limit) \
                     VALUES ({code}, '{name}', 1, {panel_code}, {panel_user}, {owner}, 0, 0, 0, 'no_reset', 0)"
                ),
            )
            .await;
        }
        let state = ApiState::new(ctx.clone());
        let path = format!("/api/webhook/nx/2/{}", webhook_key(2).unwrap());
        let other_key = format!("/api/webhook/nx/2/{}", webhook_key(1).unwrap());

        let off = post(&state, &path, "user.expiring", id).await;
        let while_off = queued(&ctx).await;
        let on = vec![("webhook_notifications_enabled", json!(true))];
        panels::update_panel(db, 2, on).await.unwrap();
        let forged = post(&state, &other_key, "user.expiring", id).await;
        let ping = post(&state, &path, "panel.ping", 0).await;
        let not_expired = post(&state, &path, "user.expired", id).await;
        let not_used_up = post(&state, &path, "user.quota_reached", id).await;
        let unknown = post(&state, &path, "user.expiring", id + 1).await;
        let quiet = queued(&ctx).await;
        let expiring = post(&state, &path, "user.expiring", id).await;
        let expiring_jobs = queued(&ctx).await;
        let past = UserModify {
            expire: Some((now_secs() - DAY).into()),
            ..UserModify::default()
        };
        client.modify_user_by_id(id, &past).await.unwrap();
        let expired = post(&state, &path, "user.expired", id).await;
        let expired_jobs = queued(&ctx).await;
        client.remove_user_by_id(id).await.unwrap();

        assert_eq!((off, while_off.len()), (200, 0));
        assert_eq!(forged, 403);
        assert_eq!([ping, not_expired, not_used_up, unknown], [200; 4]);
        assert!(quiet.is_empty(), "{quiet:?}");
        for (status, jobs) in [(expiring, expiring_jobs), (expired, expired_jobs)] {
            assert_eq!((status, jobs.len()), (200, 1));
            assert!(jobs[0].contains("600") && jobs[0].contains(&name), "{}", jobs[0]);
        }
        assert!(
            pgb_services::panels::webhooks::last_event(&ctx, 2)
                .await
                .is_some()
        );
    }

    fn user(limit: i64, used: i64, expire: i64) -> UserResponse {
        serde_json::from_value(json!({
            "id": 1, "username": "ali", "status": "active", "used_traffic": used, "data_limit": limit,
            "expire": expire, "created_at": "2025-01-01T00:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn a_notice_is_sent_only_while_it_is_true() {
        let used_up = user(100, 100, 0);
        assert_eq!(
            notice_for("user.quota_reached", &used_up, 50),
            Some(Notice::UsedUp)
        );
        assert_eq!(notice_for("user.quota_warning", &used_up, 50), None);
        let low = Notice::LowVolume {
            remaining: 20,
            percent: 80.0,
        };
        assert_eq!(notice_for("user.quota_warning", &user(100, 80, 0), 50), Some(low));
        assert_eq!(notice_for("user.quota_reached", &user(200, 100, 0), 50), None);
        assert_eq!(notice_for("user.quota_reached", &user(0, 100, 0), 50), None);
        assert_eq!(
            notice_for("user.expired", &user(0, 0, 40), 50),
            Some(Notice::Expired)
        );
        assert_eq!(notice_for("user.expired", &user(0, 0, 90), 50), None);
        let expiring = Some(Notice::Expiring { seconds: 40 });
        assert_eq!(notice_for("user.expiring", &user(0, 0, 90), 50), expiring);
        assert_eq!(notice_for("user.created", &used_up, 50), None);
    }
}
