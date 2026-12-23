use std::collections::{HashMap, HashSet};
use std::time::Instant;

use pgb_core::i18n::fa_with;
use pgb_domain::format::{PyNum, format_size};
use pgb_domain::models::Panels;
use pgb_domain::repo::panels;
use pgb_domain::repo::services::{self, ServiceVolumeRow};
use pgb_panel::PanelClient;
use pgb_panel::client::GetUsersParams;
use pgb_telegram::ParseMode;

use super::{LOG_OTHER, notify_user, panel_api, panel_webhook_notifications_enabled, py_opt};
use crate::Ctx;
use crate::billing::direct_pay::bot_text;
use crate::log_language::LogText;

const JOB: &str = "low_volume";
const LOW_VOLUME_BYTES: i64 = 1024 * 1024 * 1024;
const UNLIMITED_REMAINING: i64 = i64::MAX;
const BATCH_SIZE: i64 = 500;
const PAGE_SIZE: i64 = 500;
const EXHAUSTED_TEXT_KEY: &str = "webhook_notification_data_exhausted";

type UsernameMap = HashMap<String, Vec<ServiceVolumeRow>>;

async fn load_panel_username_map(ctx: &Ctx, panel_code: i64) -> UsernameMap {
    let mut users: UsernameMap = HashMap::new();
    let mut after_code = None;
    loop {
        let batch =
            services::get_all_services_by_panels_batch(&ctx.app.db, &[panel_code], BATCH_SIZE, after_code)
                .await;
        if batch.is_empty() {
            break;
        }
        let full = batch.len() as i64 >= BATCH_SIZE;
        after_code = batch.last().map(|row| row.code);
        for row in batch {
            if row.username.is_empty() {
                continue;
            }
            users.entry(row.username.clone()).or_default().push(row);
        }
        if !full {
            break;
        }
    }
    users
}

#[derive(Default)]
struct Stats {
    api_calls: u64,
    notifications: u64,
    tests_deleted: u64,
    fetched: usize,
}

struct PanelRun<'a> {
    ctx: &'a Ctx,
    panel: &'a Panels,
    api: PanelClient,
}

pub async fn check_low_volume(ctx: &Ctx) -> anyhow::Result<()> {
    let started = Instant::now();
    tracing::debug!("[JOB] check_low_volume started");
    let all_panels = panels::get_all_panels(&ctx.app.db).await?;
    let without_webhook: Vec<&Panels> = all_panels
        .iter()
        .filter(|p| !panel_webhook_notifications_enabled(p))
        .collect();
    if without_webhook.is_empty() {
        tracing::debug!("[JOB] check_low_volume: All panels have webhooks enabled, skipping cron job");
        return Ok(());
    }
    tracing::debug!(
        "[JOB] check_low_volume: {} panels without webhooks",
        without_webhook.len()
    );

    let mut stats = Stats::default();
    for panel in without_webhook {
        let mut users = load_panel_username_map(ctx, panel.code).await;
        let service_count: usize = users.values().map(Vec::len).sum();
        stats.fetched += service_count;
        if users.is_empty() {
            continue;
        }
        tracing::debug!(
            "[JOB] check_low_volume: Checking panel {} with {} usernames ({service_count} services)",
            panel.name,
            users.len()
        );
        let run = PanelRun {
            ctx,
            panel,
            api: panel_api(panel)?,
        };
        run.sweep(&mut users, &mut stats).await;
    }

    tracing::info!(
        "[JOB] check_low_volume | duration={:.2}s, services={}, api={}, notify={}, test_deleted={}",
        started.elapsed().as_secs_f64(),
        stats.fetched,
        stats.api_calls,
        stats.notifications,
        stats.tests_deleted
    );
    Ok(())
}

impl PanelRun<'_> {
    async fn sweep(&self, users: &mut UsernameMap, stats: &mut Stats) {
        let mut remaining_usernames: HashSet<String> = users.keys().cloned().collect();
        let mut offset = 0;
        while !remaining_usernames.is_empty() {
            stats.api_calls += 1;
            let params = GetUsersParams {
                offset: Some(offset),
                limit: Some(PAGE_SIZE),
                ..GetUsersParams::default()
            };
            let response = match self.api.get_users(&params).await {
                Ok(response) => response,
                Err(err) => {
                    tracing::error!(
                        "[JOB] check_low_volume: API error for panel {}: {err}",
                        self.panel.name
                    );
                    break;
                }
            };
            if response.users.is_empty() {
                break;
            }
            for user in &response.users {
                let Some(services) = users.get_mut(&user.username) else {
                    continue;
                };
                remaining_usernames.remove(&user.username);
                let remaining = match user.data_limit {
                    Some(limit) if limit != 0 => limit.saturating_sub(user.used_traffic),
                    _ => UNLIMITED_REMAINING,
                };
                for service in services.iter_mut() {
                    self.check_service(service, remaining, stats).await;
                }
            }
            if remaining_usernames.is_empty() || (response.users.len() as i64) < PAGE_SIZE {
                break;
            }
            offset += PAGE_SIZE;
        }
    }

    async fn check_service(&self, service: &mut ServiceVolumeRow, remaining: i64, stats: &mut Stats) {
        if service.is_test == Some(true) {
            if remaining > 0 {
                return;
            }
            return self.delete_exhausted_test(service, stats).await;
        }

        if remaining <= 0 {
            if !service.low_volume_notified {
                let message = bot_text(self.ctx, service.id.unwrap_or_default(), EXHAUSTED_TEXT_KEY)
                    .await
                    .replace("{service_code}", &service.code.to_string())
                    .replace("{config_name}", &service.username);
                if notify_user(self.ctx, JOB, service.id, &message, ParseMode::Html).await {
                    stats.notifications += 1;
                    self.set_notified(service, true).await;
                }
            }
            return;
        }

        if remaining <= LOW_VOLUME_BYTES {
            if !service.low_volume_notified {
                let text = fa_with(
                    "service_notices.low_volume",
                    &[
                        ("remaining", &format_size(Some(PyNum::Int(remaining)), 2)),
                        ("code", &service.code),
                        ("username", &service.username),
                    ],
                );
                if notify_user(self.ctx, JOB, service.id, &text, ParseMode::CustomMarkdown).await {
                    stats.notifications += 1;
                    self.set_notified(service, true).await;
                }
            }
        } else if service.low_volume_notified {
            self.set_notified(service, false).await;
        }
    }

    async fn delete_exhausted_test(&self, service: &ServiceVolumeRow, stats: &mut Stats) {
        let ctx = self.ctx;
        if let Some(panel_userid) = service.panel_userid.filter(|id| *id != 0)
            && let Err(err) = self.api.remove_user_by_id(panel_userid).await
            && !err.is_not_found()
        {
            tracing::warn!(
                "[JOB] check_low_volume: test service {} kept, could not remove {} from panel: {err}",
                service.code,
                service.username
            );
            return;
        }
        if !services::delete_service(&ctx.app.db, service.code).await.0 {
            return;
        }
        stats.tests_deleted += 1;
        tracing::info!(
            "[JOB] check_low_volume: deleted test service {} (volume_exhausted=True)",
            service.code
        );
        let text = fa_with(
            "service_notices.trial_used_up",
            &[("username", &service.username)],
        );
        notify_user(ctx, JOB, service.id, &text, ParseMode::CustomMarkdown).await;
        let log = LogText::t(
            "admin_logs.trial_deleted_used_up",
            &[
                ("code", &service.code),
                ("username", &service.username),
                ("user_id", &py_opt(service.id)),
                ("panel", &self.panel.name),
            ],
        );
        ctx.enqueue_log_text(LOG_OTHER, log).await;
    }

    async fn set_notified(&self, service: &mut ServiceVolumeRow, notified: bool) {
        services::update_service(
            &self.ctx.app.db,
            service.code,
            vec![("low_volume_notified", notified.into())],
        )
        .await;
        service.low_volume_notified = notified;
    }
}
