use std::collections::{HashMap, HashSet};
use std::time::Instant;

use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_core::time::now_secs;
use pgb_domain::format::{DateInput, PyNum, format_size, timestamp_to_persian_expiry};
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::{panels, services};
use pgb_panel::models::{UserResponse, UserStatus};
use pgb_panel::{DateTimeOrInt, PanelError};
use pgb_telegram::ParseMode;

use super::{
    LOG_OTHER, notify_user, panel_api, panel_expired_auto_delete_enabled, panel_expired_grace_days,
    panel_webhook_notifications_enabled, persian_expiry, py_opt,
};
use crate::Ctx;
use crate::log_language::LogText;

const JOB: &str = "expiration";
const BATCH_SIZE: i64 = 500;
const FLAG_FLUSH_EVERY: usize = 25;
const DAY_SECONDS: i64 = 86_400;

type Cursor = (Option<i64>, Option<i64>);

fn truthy(value: Option<i64>) -> Option<i64> {
    value.filter(|value| *value != 0)
}

fn panel_for<'a>(service: &Service, by_code: &HashMap<i64, &'a Panels>) -> Option<&'a Panels> {
    truthy(service.in_panel).and_then(|code| by_code.get(&code).copied())
}

pub async fn cleanup_expired_test_services(ctx: &Ctx, down: &mut HashSet<i64>) -> anyhow::Result<u64> {
    let db = &ctx.app.db;
    let all_panels = panels::get_all_panels(db).await?;
    if all_panels.is_empty() {
        return Ok(0);
    }
    let by_code: HashMap<i64, &Panels> = all_panels.iter().map(|p| (p.code, p)).collect();
    let panel_codes: Vec<i64> = all_panels.iter().map(|p| p.code).collect();
    let current_time = now_secs();
    let mut total_deleted = 0;
    let mut cursor: Cursor = (None, None);
    loop {
        let batch = services::get_expired_test_services_batch(
            db,
            &panel_codes,
            current_time,
            BATCH_SIZE,
            cursor.0,
            cursor.1,
        )
        .await;
        if batch.is_empty() {
            break;
        }
        let mut codes = Vec::with_capacity(batch.len());
        let mut deleted = Vec::with_capacity(batch.len());
        for service in &batch {
            let panel = panel_for(service, &by_code);
            if remove_expired_user(ctx, service, panel, current_time, down)
                .await
                .is_none()
            {
                continue;
            }
            codes.push(service.code);
            deleted.push((service, panel));
        }

        total_deleted += services::bulk_delete_services(db, &codes).await;
        for (service, panel) in deleted {
            let text = fa_with(
                "service_notices.trial_expired",
                &[("username", &service.username)],
            );
            notify_user(ctx, JOB, service.id, &text, ParseMode::CustomMarkdown).await;
            let panel_name = panel.map_or("—", |p| p.name.as_str());
            let log = LogText::t(
                "admin_logs.trial_deleted_expired",
                &[
                    ("code", &service.code),
                    ("username", &service.username),
                    ("user_id", &py_opt(service.id)),
                    ("panel", &panel_name),
                ],
            );
            ctx.enqueue_log_text(LOG_OTHER, log).await;
        }
        if (batch.len() as i64) < BATCH_SIZE {
            break;
        }
        if let Some(last) = batch.last() {
            cursor = (last.expiration_time, Some(last.code));
        }
    }
    if total_deleted > 0 {
        tracing::info!("[JOB] cleanup_expired_test_services | deleted={total_deleted}");
    }
    Ok(total_deleted)
}

pub async fn cleanup_expired_paid_services(
    ctx: &Ctx,
    panel_codes: &[i64],
    current_time: i64,
    down: &mut HashSet<i64>,
) -> anyhow::Result<u64> {
    if panel_codes.is_empty() {
        return Ok(0);
    }
    let all_panels = panels::get_all_panels(&ctx.app.db).await?;
    let wanted: HashSet<i64> = panel_codes.iter().copied().collect();
    let mut groups: Vec<(i64, Vec<&Panels>)> = Vec::new();
    for panel in &all_panels {
        if !wanted.contains(&panel.code) || !panel_expired_auto_delete_enabled(panel) {
            continue;
        }
        let grace_days = panel_expired_grace_days(Some(panel));
        match groups.iter_mut().find(|(days, _)| *days == grace_days) {
            Some((_, members)) => match members.iter_mut().find(|p| p.code == panel.code) {
                Some(existing) => *existing = panel,
                None => members.push(panel),
            },
            None => groups.push((grace_days, vec![panel])),
        }
    }
    let mut deletions = 0;
    for (grace_days, members) in &groups {
        deletions += cleanup_paid_for_grace(ctx, members, current_time, *grace_days, down).await?;
    }
    if deletions > 0 {
        tracing::info!("[JOB] cleanup_expired_paid_services | deleted={deletions}");
    }
    Ok(deletions)
}

async fn cleanup_paid_for_grace(
    ctx: &Ctx,
    members: &[&Panels],
    current_time: i64,
    grace_days: i64,
    down: &mut HashSet<i64>,
) -> anyhow::Result<u64> {
    let db = &ctx.app.db;
    let by_code: HashMap<i64, &Panels> = members.iter().map(|p| (p.code, *p)).collect();
    let panel_codes: Vec<i64> = members.iter().map(|p| p.code).collect();
    let mut deletions = 0;
    let mut cursor: Cursor = (None, None);
    loop {
        let batch = services::get_services_expired_grace_period_batch(
            db,
            &panel_codes,
            current_time,
            BATCH_SIZE,
            cursor.0,
            cursor.1,
            grace_days * DAY_SECONDS,
        )
        .await;
        if batch.is_empty() {
            break;
        }
        let mut codes = Vec::with_capacity(batch.len());
        let mut notify = Vec::with_capacity(batch.len());
        for service in &batch {
            let panel = panel_for(service, &by_code);
            let Some(removed) = remove_expired_user(ctx, service, panel, current_time, down).await else {
                continue;
            };
            codes.push(service.code);
            notify.push((service, panel, removed.user));
        }

        deletions += services::bulk_delete_services(db, &codes).await;
        for (service, panel, user_info) in notify {
            let text = fa_with(
                "service_notices.deleted",
                &[
                    ("code", &service.code),
                    ("username", &service.username),
                    ("days", &grace_days),
                ],
            );
            notify_user(ctx, JOB, service.id, &text, ParseMode::Html).await;
            let log = paid_deletion_log(service, panel, user_info.as_ref(), current_time, grace_days)?;
            ctx.enqueue_log_text(LOG_OTHER, log).await;
        }
        if (batch.len() as i64) < BATCH_SIZE {
            break;
        }
        if let Some(last) = batch.last() {
            cursor = (last.expiration_time, Some(last.code));
        }
    }
    Ok(deletions)
}

struct RemovedUser {
    user: Option<UserResponse>,
}

/// `None` keeps the service: the panel gave no usable answer, or the user has not expired there.
async fn remove_expired_user(
    ctx: &Ctx,
    service: &Service,
    panel: Option<&Panels>,
    current_time: i64,
    down: &mut HashSet<i64>,
) -> Option<RemovedUser> {
    let (code, username) = (service.code, &service.username);
    let panel = panel?;
    if down.contains(&panel.code) {
        return None;
    }
    let mut note_failure = |err: &PanelError| {
        if err.status().is_none() || err.is_status(401) {
            tracing::warn!(
                "panel {} gives no answer, its services are skipped in this run",
                panel.code
            );
            down.insert(panel.code);
        }
    };
    let api = panel_api(panel)
        .inspect_err(|err| tracing::error!("Service {code} kept, no panel client: {err}"))
        .ok()?;
    let found = match truthy(service.panel_userid) {
        Some(panel_userid) => api.get_user_by_id(panel_userid).await,
        None => api.get_user_by_username(username).await,
    };
    let user = match found {
        Ok(user) => user,
        Err(err) if err.is_not_found() => return Some(RemovedUser { user: None }),
        Err(err) => {
            tracing::warn!("Service {code} kept, could not get {username} from panel: {err}");
            note_failure(&err);
            return None;
        }
    };
    let expire = truthy(user.expire.as_ref().map(DateTimeOrInt::timestamp));
    if expire.is_none_or(|expire| expire > current_time) {
        sync_expiry(ctx, code, expire).await;
        return None;
    }
    match api.remove_user_by_id(user.id).await {
        Err(err) if !err.is_not_found() => {
            tracing::error!("Service {code} kept, could not remove {username} from panel: {err}");
            note_failure(&err);
            None
        }
        _ => Some(RemovedUser { user: Some(user) }),
    }
}

async fn sync_expiry(ctx: &Ctx, code: i64, expiration_time: Option<i64>) {
    let (updated, message) = services::update_service(
        &ctx.app.db,
        code,
        vec![
            ("expiration_time", expiration_time.into()),
            ("warning", 0_i64.into()),
            ("warning_time", 0_i64.into()),
            ("expire_notified", false.into()),
        ],
    )
    .await;
    if !updated {
        tracing::error!("Could not sync the expiry of service {code}: {message}");
    }
}

fn panel_expiry_label(expire: &DateTimeOrInt) -> anyhow::Result<Option<String>> {
    let input = match expire {
        DateTimeOrInt::Int(0) => return Ok(None),
        DateTimeOrInt::Int(value) => DateInput::Timestamp(*value as f64),
        DateTimeOrInt::DateTime(value) if value.is_aware() => DateInput::Aware(value.to_utc().fixed_offset()),
        DateTimeOrInt::DateTime(value) => DateInput::Naive(value.naive_local()),
    };
    Ok(Some(timestamp_to_persian_expiry(input)?))
}

fn line(log: &mut LogText, key: &str, value: &str) {
    log.append(&LogText::t(key, &[("value", &value)]));
}

fn paid_deletion_log(
    service: &Service,
    panel: Option<&Panels>,
    user_info: Option<&UserResponse>,
    current_time: i64,
    grace_days: i64,
) -> anyhow::Result<LogText> {
    let size = |bytes: i64| format_size(Some(PyNum::Int(bytes)), 2);
    let mut log = LogText::t(
        "admin_logs.expired_service",
        &[
            ("days", &grace_days),
            ("code", &service.code),
            ("user_id", &py_opt(service.id)),
            ("username", &service.username),
        ],
    );
    if let Some(panel) = panel {
        line(&mut log, "admin_logs.expired_service_panel", &panel.name);
    }
    if let Some(expiration) = truthy(service.expiration_time) {
        line(
            &mut log,
            "admin_logs.expired_service_expired",
            &persian_expiry(expiration)?,
        );
    }
    if let Some(created) = truthy(service.createtime) {
        line(
            &mut log,
            "admin_logs.expired_service_created",
            &persian_expiry(created)?,
        );
    }
    line(
        &mut log,
        "admin_logs.expired_service_deleted",
        &persian_expiry(current_time)?,
    );
    if let Some(user) = user_info {
        let used = user.used_traffic;
        line(&mut log, "admin_logs.expired_service_used", &size(used));
        if let Some(limit) = truthy(user.data_limit) {
            line(&mut log, "admin_logs.expired_service_limit", &size(limit));
            let remaining = limit.saturating_sub(used);
            if remaining > 0 {
                line(&mut log, "admin_logs.expired_service_remaining", &size(remaining));
            } else {
                log.append(&LogText::t("admin_logs.expired_service_used_up", &[]));
            }
        }
        if let Some(expire) = &user.expire
            && let Some(label) = panel_expiry_label(expire)?
        {
            line(&mut log, "admin_logs.expired_service_panel_expiry", &label);
        }
        if user.status == UserStatus::Active {
            log.append(&LogText::t("admin_logs.expired_service_active", &[]));
        } else {
            log.append(&LogText::t("admin_logs.expired_service_inactive", &[]));
        }
    } else if let Some(package_size) = truthy(service.package_size) {
        line(
            &mut log,
            "admin_logs.expired_service_package",
            &size(package_size),
        );
        log.append(&LogText::t("admin_logs.expired_service_no_panel_details", &[]));
    }
    Ok(log)
}

async fn flush_flags(ctx: &Ctx, notified: &mut Vec<i64>, warned: &mut Vec<i64>, current_time: i64) {
    let db = &ctx.app.db;
    if !notified.is_empty() {
        let values = vec![("expire_notified", true.into())];
        if let Err(err) = services::update_services_bulk(db, notified, values).await {
            tracing::error!("{err}");
        }
        notified.clear();
    }
    if !warned.is_empty() {
        let values = vec![("warning", 1_i64.into()), ("warning_time", current_time.into())];
        if let Err(err) = services::update_services_bulk(db, warned, values).await {
            tracing::error!("{err}");
        }
        warned.clear();
    }
}

fn remaining_parts(seconds: i64) -> (i64, i64, i64) {
    (
        seconds.div_euclid(86_400),
        seconds.rem_euclid(86_400) / 3600,
        seconds.rem_euclid(3600) / 60,
    )
}

fn remaining_text((days, hours, minutes): (i64, i64, i64)) -> String {
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(fa_with("format.days", &[("count", &days)]));
    }
    if hours > 0 {
        parts.push(fa_with("format.hours", &[("count", &hours)]));
    }
    if minutes > 0 || parts.is_empty() {
        parts.push(fa_with("format.minutes", &[("count", &minutes)]));
    }
    parts.join(fa("format.and"))
}

#[derive(Default)]
struct Counters {
    expiry: u64,
    warning: u64,
    checked: u64,
}

pub async fn handle_service_expiration(ctx: &Ctx) -> anyhow::Result<()> {
    let started = Instant::now();
    tracing::debug!("[JOB] handle_service_expiration started");
    let db = &ctx.app.db;
    let current_time = now_secs();
    let expiring_time = current_time + 24 * 60 * 60;

    let all_panels = panels::get_all_panels(db).await?;
    let without_webhook: Vec<&Panels> = all_panels
        .iter()
        .filter(|p| !panel_webhook_notifications_enabled(p))
        .collect();
    let all_codes: Vec<i64> = all_panels.iter().map(|p| p.code).collect();

    let mut down = HashSet::new();
    cleanup_expired_test_services(ctx, &mut down).await?;
    let cleanup_deletions = cleanup_expired_paid_services(ctx, &all_codes, current_time, &mut down).await?;

    if without_webhook.is_empty() {
        tracing::debug!(
            "[JOB] handle_service_expiration: All panels have webhooks enabled, skipping notifications. \
             Cleanup deleted {cleanup_deletions} paid services. Elapsed: {:.2}s",
            started.elapsed().as_secs_f64()
        );
        return Ok(());
    }

    let codes: Vec<i64> = without_webhook.iter().map(|p| p.code).collect();
    let by_code: HashMap<i64, &Panels> = without_webhook.iter().map(|p| (p.code, *p)).collect();
    tracing::debug!(
        "[JOB] handle_service_expiration: {} panels without webhooks",
        without_webhook.len()
    );

    let mut counters = Counters::default();
    let mut cursor: Cursor = (None, None);
    let mut total_processed = 0usize;
    loop {
        let batch = services::get_services_for_expiration_check_batch(
            db,
            &codes,
            current_time,
            expiring_time,
            BATCH_SIZE,
            cursor.0,
            cursor.1,
        )
        .await;
        if batch.is_empty() {
            break;
        }
        tracing::debug!(
            "[JOB] handle_service_expiration: Processing batch size={} after=({},{})",
            batch.len(),
            py_opt(cursor.0),
            py_opt(cursor.1)
        );
        total_processed += batch.len();

        let mut notified = Vec::new();
        let mut warned = Vec::new();
        let outcome = async {
            for service in &batch {
                if notified.len() + warned.len() >= FLAG_FLUSH_EVERY {
                    flush_flags(ctx, &mut notified, &mut warned, current_time).await;
                }
                process_service(
                    ctx,
                    service,
                    &by_code,
                    current_time,
                    expiring_time,
                    &mut counters,
                    &mut notified,
                    &mut warned,
                )
                .await?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        flush_flags(ctx, &mut notified, &mut warned, current_time).await;
        outcome?;

        if let Some(last) = batch.last() {
            cursor = (last.expiration_time, Some(last.code));
        }
        if (batch.len() as i64) < BATCH_SIZE {
            break;
        }
    }

    tracing::info!(
        "[JOB] handle_service_expiration | duration={:.2}s, total={total_processed}, checked={}, \
         expiry_notify={}, warn_notify={}, deleted={cleanup_deletions}",
        started.elapsed().as_secs_f64(),
        counters.checked,
        counters.expiry,
        counters.warning,
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn process_service(
    ctx: &Ctx,
    service: &Service,
    by_code: &HashMap<i64, &Panels>,
    current_time: i64,
    expiring_time: i64,
    counters: &mut Counters,
    notified: &mut Vec<i64>,
    warned: &mut Vec<i64>,
) -> anyhow::Result<()> {
    let is_test = service.is_test == Some(true);
    counters.checked += 1;
    if let Some(expiration) = truthy(service.expiration_time)
        && current_time < expiration
        && expiration <= expiring_time
        && !service.expire_notified
    {
        let left = remaining_parts(expiration - current_time);
        let message = fa_with(
            "service_notices.expires_soon",
            &[
                ("code", &service.code),
                ("username", &service.username),
                ("left", &remaining_text(left)),
            ],
        );
        if notify_user(ctx, JOB, service.id, &message, ParseMode::Html).await {
            counters.expiry += 1;
            notified.push(service.code);
            let (days, hours, minutes) = left;
            let log = LogText::t(
                "admin_logs.expires_soon",
                &[
                    ("notice", &message),
                    ("user_id", &py_opt(service.id)),
                    ("code", &service.code),
                    ("username", &service.username),
                    ("days", &days),
                    ("hours", &hours),
                    ("minutes", &minutes),
                ],
            );
            ctx.enqueue_log_text(LOG_OTHER, log).await;
        }
    }

    if !is_test
        && let Some(expiration) = truthy(service.expiration_time)
        && expiration <= current_time
        && service.warning == 0
    {
        let panel = service.in_panel.and_then(|code| by_code.get(&code).copied());
        let delete_note = |lang: &str| {
            if panel.is_none_or(panel_expired_auto_delete_enabled) {
                let days = panel_expired_grace_days(panel);
                I18n::global().t("service_notices.delete_note", Some(lang), &[("days", &days)])
            } else {
                String::new()
            }
        };
        let message = fa_with(
            "service_notices.expired",
            &[
                ("code", &service.code),
                ("username", &service.username),
                ("delete_note", &delete_note(DEFAULT_LANGUAGE)),
            ],
        );
        if notify_user(ctx, JOB, service.id, &message, ParseMode::Html).await {
            warned.push(service.code);
            counters.warning += 1;
            let log = LogText::t(
                "admin_logs.service_expired",
                &[
                    ("notice", &message),
                    ("user_id", &py_opt(service.id)),
                    ("code", &service.code),
                    ("username", &service.username),
                    ("delete_note", &delete_note("en")),
                ],
            );
            ctx.enqueue_log_text(LOG_OTHER, log).await;
        }
    }
    Ok(())
}
