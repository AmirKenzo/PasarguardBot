use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder, fa, tr};
use pgb_core::time::now_secs;
use pgb_domain::db::SqlValue;
use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::format::traffic::{PyNum, format_size_in};
use pgb_domain::models::{Panels, Service};
use pgb_domain::pyfmt::fmt_g;
use pgb_domain::repo::{panels as panels_repo, services as services_repo};
use pgb_panel::PanelClient;
use pgb_panel::error::PanelError;
use pgb_panel::models::{AdminDetails, BulkUser, PermissionValue, UserModify};
use serde_json::Value;

use crate::Ctx;
use crate::billing::panel_tools::{panel_client, require_panel_userid};
use crate::lifecycle::trial_end::trial_ended;
use crate::log_language::LogText;
use crate::payments::support::{log_type, py_str};

pub const ALL_PANELS: &str = "all";
const MAX_ISSUES: usize = 10;
const SCOPE_ALL: i64 = 2;

const PROGRESS_INTERVAL: Duration = Duration::from_secs(10);

pub type ProgressCallback = std::sync::Arc<
    dyn Fn(BulkState, Vec<String>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

pub fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit - 1).collect();
    out.push('…');
    out
}

fn remember_issue(issues: &mut Vec<String>, text: &str) {
    issues.push(shorten(text, 220));
    if issues.len() > MAX_ISSUES {
        let extra = issues.len() - MAX_ISSUES;
        issues.drain(..extra);
    }
}

pub fn panel_label(panel: &Panels) -> String {
    if panel.name.is_empty() {
        tr("bulk_increase.panel_label", &[("code", &panel.code)])
    } else {
        panel.name.clone()
    }
}

fn format_amount(value: f64) -> String {
    if value.fract() == 0.0 && value.is_finite() {
        format!("{}", value as i64)
    } else {
        fmt_g(value)
    }
}

fn text_in(lang: &str, key: &str, placeholders: &[Placeholder<'_>]) -> String {
    I18n::global().t(key, Some(lang), placeholders)
}

fn volume_action(value: Option<f64>, lang: &str) -> String {
    let value = value.unwrap_or(0.0);
    let key = if value > 0.0 {
        "bulk_increase.add_gigabytes"
    } else if value < 0.0 {
        "bulk_increase.subtract_gigabytes"
    } else {
        "bulk_increase.unchanged"
    };
    text_in(lang, key, &[("value", &format_amount(value.abs()))])
}

fn days_action(value: Option<i64>, lang: &str) -> String {
    let value = value.unwrap_or(0);
    let key = match value.cmp(&0) {
        Ordering::Greater => "bulk_increase.add_days",
        Ordering::Less => "bulk_increase.subtract_days",
        Ordering::Equal => "bulk_increase.unchanged",
    };
    text_in(lang, key, &[("value", &value.unsigned_abs())])
}

pub fn operation_texts(volume: Option<&str>, time_days: Option<&str>) -> (String, String) {
    let volume = volume.and_then(|raw| raw.trim().parse().ok());
    let days = time_days.and_then(|raw| raw.trim().parse().ok());
    (
        volume_action(volume, DEFAULT_LANGUAGE),
        days_action(days, DEFAULT_LANGUAGE),
    )
}

fn size_delta(value: i64, lang: &str) -> String {
    let key = match value.cmp(&0) {
        Ordering::Greater => "bulk_increase.add_size",
        Ordering::Less => "bulk_increase.subtract_size",
        Ordering::Equal => "bulk_increase.no_change",
    };
    let size = format_size_in(Some(PyNum::Int(value.saturating_abs())), 2, lang);
    text_in(lang, key, &[("size", &size)])
}

fn days_delta(value: i64, lang: &str) -> String {
    if value == 0 {
        text_in(lang, "bulk_increase.no_change", &[])
    } else {
        days_action(Some(value), lang)
    }
}

pub fn format_signed_size_delta(value: i64) -> String {
    size_delta(value, DEFAULT_LANGUAGE)
}

pub fn format_signed_days_delta(value: i64) -> String {
    days_delta(value, DEFAULT_LANGUAGE)
}

#[derive(Clone, Copy)]
struct Operation {
    volume: Option<f64>,
    days: Option<i64>,
    bulk_panels: usize,
    manual_panels: usize,
}

impl Operation {
    fn mode_text(self, lang: &str) -> String {
        let key = if self.bulk_panels > 0 && self.manual_panels > 0 {
            "bulk_increase.mode_mixed"
        } else if self.bulk_panels > 0 {
            "bulk_increase.mode_bulk"
        } else {
            "bulk_increase.mode_manual"
        };
        text_in(
            lang,
            key,
            &[
                ("bulk_panels", &self.bulk_panels),
                ("manual_panels", &self.manual_panels),
            ],
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct BulkState {
    pub panel_text: String,
    pub panel_count: usize,
    pub volume_text: String,
    pub time_text: String,
    pub mode_text: String,
    pub total: i64,
    pub processed: i64,
    pub success: i64,
    pub failed: i64,
    pub skipped: i64,
    pub total_volume_added: i64,
    pub total_time_added: i64,
    pub affected_users: HashSet<i64>,
    pub current_panel: String,
}

fn build_log_message(state: &BulkState, operation: Operation, admin_id: Option<i64>) -> LogText {
    let admin = admin_id.map_or_else(|| "None".to_string(), |id| id.to_string());
    let render = |lang: &str| {
        text_in(
            lang,
            "admin_logs.bulk_increase",
            &[
                ("admin_id", &admin),
                ("volume", &volume_action(operation.volume, lang)),
                ("time", &days_action(operation.days, lang)),
                ("mode", &operation.mode_text(lang)),
                ("total", &state.total),
                ("success", &state.success),
                ("failed", &state.failed),
                ("skipped", &state.skipped),
                ("users", &state.affected_users.len()),
                ("volume_change", &size_delta(state.total_volume_added, lang)),
                ("time_change", &days_delta(state.total_time_added, lang)),
            ],
        )
    };
    LogText::new(render(DEFAULT_LANGUAGE), render("en"))
}

pub async fn resolve_bulk_panels(ctx: &Ctx, panel_code: &str) -> anyhow::Result<Vec<Panels>> {
    let db = &ctx.app.db;
    if panel_code == ALL_PANELS {
        return Ok(panels_repo::get_all_panels_reverse(db).await?);
    }
    if panel_code.is_empty() {
        return Ok(Vec::new());
    }
    let code: i64 = panel_code.parse()?;
    Ok(panels_repo::get_panel_by_code(db, code)
        .await?
        .into_iter()
        .collect())
}

fn scope_value(value: Option<PermissionValue>) -> i64 {
    match value {
        None | Some(PermissionValue::Bool(false)) => 0,
        Some(PermissionValue::Bool(true)) => SCOPE_ALL,
        Some(PermissionValue::Scope(scope)) => scope.as_i64(),
    }
}

fn admin_bulk_strategy(admin: &AdminDetails) -> (bool, String) {
    let role = admin.role.as_ref();
    let owner = admin
        .extra
        .get("is_owner")
        .is_some_and(crate::payments::support::truthy)
        || role.and_then(|role| role.is_owner).unwrap_or(false);
    if owner {
        return (true, tr("bulk_increase.access_owner", &[]));
    }
    let permissions = role.and_then(|role| role.permissions.as_ref());
    let users_update = scope_value(
        permissions
            .and_then(|p| p.users.as_ref())
            .and_then(|users| users.update),
    );
    let read_simple = permissions
        .and_then(|p| p.admins.as_ref())
        .and_then(|admins| admins.read_simple)
        .unwrap_or(false);
    if users_update >= SCOPE_ALL && read_simple {
        return (true, tr("bulk_increase.access_confirmed", &[]));
    }
    let mut missing = Vec::new();
    if users_update < SCOPE_ALL {
        missing.push("users.update = all");
    }
    if !read_simple {
        missing.push("admins.read_simple = true");
    }
    (
        false,
        tr(
            "bulk_increase.access_missing",
            &[("missing", &missing.join(fa("format.and")))],
        ),
    )
}

fn exception_detail(err: &PanelError) -> String {
    if let (Some(status), Some(body)) = (err.status(), err.body()) {
        let detail = match serde_json::from_str::<Value>(body) {
            Ok(Value::Object(map)) => map.get("detail").cloned().unwrap_or(Value::Null),
            Ok(other) => other,
            Err(_) => Value::String(body.to_string()),
        };
        if crate::payments::support::truthy(&detail) {
            return format!("HTTP {status}: {}", py_str(&detail));
        }
    }
    err.to_string()
}

fn preflight_detail(err: &PanelError) -> String {
    let detail = exception_detail(err);
    let lower = detail.to_lowercase();
    if lower.contains("temporary failure in name resolution")
        || lower.contains("name or service not known")
        || lower.contains("dns error")
    {
        return tr("bulk_increase.dns_error", &[]);
    }
    if lower.contains("permission denied: users.update requires scope=all") {
        return tr("bulk_increase.needs_users_update", &[]);
    }
    if lower.contains("permission denied: admins.read_simple") {
        return tr("bulk_increase.needs_read_simple", &[]);
    }
    shorten(&detail, 160)
}

#[derive(Debug, Clone)]
pub struct Strategy {
    pub can_bulk: bool,
    pub admin_id: Option<i64>,
    pub reason: String,
}

async fn panel_strategy(panel: &Panels) -> Strategy {
    let client = panel_client(panel);
    let Ok(client) = client.pasarguard() else {
        return Strategy {
            can_bulk: false,
            admin_id: None,
            reason: tr("bulk_increase.no_bulk_support", &[]),
        };
    };
    match client.get_current_admin().await {
        Ok(admin) => {
            let (mut can_bulk, mut reason) = admin_bulk_strategy(&admin);
            if can_bulk && admin.id.is_none() {
                can_bulk = false;
                reason = tr("bulk_increase.admin_id_unknown", &[]);
            }
            tracing::debug!("bulk increase: panel {} strategy: {reason}", panel.code);
            Strategy {
                can_bulk,
                admin_id: admin.id,
                reason,
            }
        }
        Err(err) => {
            let detail = preflight_detail(&err);
            tracing::debug!(
                "bulk increase: panel {} /api/admin check failed: {detail}",
                panel.code
            );
            Strategy {
                can_bulk: false,
                admin_id: None,
                reason: tr("bulk_increase.admin_check_failed", &[("detail", &detail)]),
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PanelJob {
    pub panel: Panels,
    pub services: Vec<Service>,
    pub has_ended_trials: bool,
}

/// The panel's own bulk call reaches every user, so a panel with ended trials is done one by one.
pub async fn get_panel_strategies(jobs: &[PanelJob]) -> BTreeMap<i64, Strategy> {
    let mut strategies = BTreeMap::new();
    for job in jobs {
        let mut strategy = panel_strategy(&job.panel).await;
        if strategy.can_bulk && job.has_ended_trials {
            strategy.can_bulk = false;
            strategy.reason = tr("bulk_increase.ended_trials", &[]);
        }
        strategies.insert(job.panel.code, strategy);
    }
    strategies
}

/// Ended trials are left out: extra days or data must not bring them back to life.
pub async fn load_panel_jobs(ctx: &Ctx, panels: &[Panels]) -> Vec<PanelJob> {
    let now = now_secs();
    let mut jobs = Vec::with_capacity(panels.len());
    for panel in panels {
        let mut services = services_repo::get_panel_active_services(&ctx.app.db, panel.code).await;
        let found = services.len();
        services.retain(|service| !trial_ended(service, now));
        jobs.push(PanelJob {
            panel: panel.clone(),
            has_ended_trials: services.len() < found,
            services,
        });
    }
    jobs
}

pub fn job_valid_count(services: &[Service], bulk: bool) -> i64 {
    services
        .iter()
        .filter(|s| !s.username.is_empty() && (bulk || s.panel_userid.is_some_and(|id| id != 0)))
        .count() as i64
}

struct BulkRun<'a> {
    ctx: &'a Ctx,
    state: BulkState,
    issues: Vec<String>,
    on_progress: Option<ProgressCallback>,
    last_report: Option<std::time::Instant>,
}

impl BulkRun<'_> {
    async fn report(&mut self, force: bool) {
        let now = std::time::Instant::now();
        if !force
            && self
                .last_report
                .is_some_and(|last| now.duration_since(last) < PROGRESS_INTERVAL)
        {
            return;
        }
        self.last_report = Some(now);
        if let Some(callback) = &self.on_progress {
            callback(self.state.clone(), self.issues.clone()).await;
        }
    }

    async fn process_with_bulk(
        &mut self,
        panel: &Panels,
        services: &[Service],
        strategy: &Strategy,
        volume_bytes: i64,
        time_days: i64,
    ) {
        let label = panel_label(panel);
        self.state.current_panel = format!("{label} (bulk)");
        let Some(admin_id) = strategy.admin_id else {
            remember_issue(
                &mut self.issues,
                &tr("bulk_increase.issue_no_admin_id", &[("panel", &label)]),
            );
            self.process_manually(panel, services, volume_bytes, time_days)
                .await;
            return;
        };
        let mut valid: Vec<&Service> = Vec::new();
        for service in services {
            if !service.username.is_empty() {
                valid.push(service);
            } else {
                self.state.skipped += 1;
                remember_issue(
                    &mut self.issues,
                    &tr(
                        "bulk_increase.issue_empty_username",
                        &[("panel", &label), ("code", &service.code)],
                    ),
                );
            }
        }
        if valid.is_empty() {
            self.report(true).await;
            return;
        }
        let expire_seconds = if time_days != 0 { time_days * 86400 } else { 0 };
        let client = panel_client(panel);
        let bulk = |dry_run: bool, amount: i64| BulkUser {
            dry_run: dry_run.then_some(true),
            admins: Some(vec![admin_id]),
            amount,
            ..BulkUser::default()
        };
        let dry_run = async {
            if volume_bytes != 0 {
                client
                    .pasarguard()?
                    .bulk_modify_users_datalimit(&bulk(true, volume_bytes))
                    .await?;
            }
            if expire_seconds != 0 {
                client
                    .pasarguard()?
                    .bulk_modify_users_expire(&bulk(true, expire_seconds))
                    .await?;
            }
            Ok::<(), PanelError>(())
        };
        if let Err(err) = dry_run.await {
            remember_issue(
                &mut self.issues,
                &tr(
                    "bulk_increase.issue_dry_run",
                    &[("panel", &label), ("detail", &exception_detail(&err))],
                ),
            );
            tracing::warn!(
                "Bulk dry-run failed for panel {}, falling back to manual: {err}",
                panel.code
            );
            let owned: Vec<Service> = valid.into_iter().cloned().collect();
            self.process_manually(panel, &owned, volume_bytes, time_days)
                .await;
            return;
        }
        let apply = async {
            if volume_bytes != 0 {
                client
                    .pasarguard()?
                    .bulk_modify_users_datalimit(&bulk(false, volume_bytes))
                    .await?;
            }
            if expire_seconds != 0 {
                client
                    .pasarguard()?
                    .bulk_modify_users_expire(&bulk(false, expire_seconds))
                    .await?;
            }
            Ok::<(), PanelError>(())
        };
        if let Err(err) = apply.await {
            self.state.failed += valid.len() as i64;
            self.state.processed += valid.len() as i64;
            remember_issue(
                &mut self.issues,
                &tr(
                    "bulk_increase.issue_bulk_failed",
                    &[("panel", &label), ("detail", &exception_detail(&err))],
                ),
            );
            tracing::error!("Bulk increase failed for panel {}: {err}", panel.code);
            self.report(true).await;
            return;
        }

        // The panel skips users without a volume or time limit too.
        let mut updates: Vec<(i64, Vec<(&str, SqlValue)>)> = Vec::new();
        let mut changed: Vec<i64> = Vec::new();
        let mut volume_delta = 0;
        let mut extended = 0;
        for service in &valid {
            let mut fields: Vec<(&str, SqlValue)> = Vec::new();
            if volume_bytes != 0
                && let Some(current) = service.package_size.filter(|size| *size != 0)
            {
                let next = (current + volume_bytes).max(0);
                fields.push(("package_size", next.into()));
                volume_delta += next - current;
            }
            if expire_seconds != 0
                && let Some(expire) = service.expiration_time.filter(|expire| *expire != 0)
            {
                fields.push(("expiration_time", (expire + expire_seconds).into()));
                extended += 1;
            }
            if !fields.is_empty() {
                updates.push((service.code, fields));
                changed.extend(service.id);
            }
        }
        let expected = updates.len();
        let (matched, updated) = services_repo::bulk_update_services(&self.ctx.app.db, updates).await;
        if updated != expected {
            remember_issue(
                &mut self.issues,
                &tr(
                    "bulk_increase.issue_db_partial",
                    &[
                        ("panel", &label),
                        ("updated", &updated),
                        ("expected", &expected),
                        ("matched", &matched),
                    ],
                ),
            );
        }
        let success = expected as i64;
        self.state.success += success;
        self.state.skipped += valid.len() as i64 - success;
        self.state.processed += valid.len() as i64;
        if volume_bytes != 0 {
            self.state.total_volume_added += volume_delta;
        }
        if time_days != 0 {
            self.state.total_time_added += time_days * extended;
        }
        self.state.affected_users.extend(changed);
        self.report(true).await;
    }

    async fn process_manually(
        &mut self,
        panel: &Panels,
        services: &[Service],
        volume_bytes: i64,
        time_days: i64,
    ) {
        let label = panel_label(panel);
        self.state.current_panel = tr("bulk_increase.current_panel_manual", &[("panel", &label)]);
        let client = panel_client(panel);
        for service in services {
            let username = Some(service.username.as_str()).filter(|u| !u.is_empty());
            let Some(username) = username.filter(|_| service.panel_userid.is_some_and(|id| id != 0)) else {
                self.state.skipped += 1;
                let issue = match username {
                    None => tr(
                        "bulk_increase.issue_empty_username",
                        &[("panel", &label), ("code", &service.code)],
                    ),
                    Some(name) => tr(
                        "bulk_increase.issue_not_synced",
                        &[("panel", &label), ("username", &name)],
                    ),
                };
                remember_issue(&mut self.issues, &issue);
                self.report(false).await;
                continue;
            };
            match self
                .modify_one(&client, &label, service, volume_bytes, time_days)
                .await
            {
                Ok(()) => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(err) => {
                    self.state.failed += 1;
                    self.state.processed += 1;
                    remember_issue(&mut self.issues, &format!("{label} / {username}: {err}"));
                    tracing::error!("Error updating service {}: {err}", service.code);
                }
            }
            self.report(false).await;
        }
        self.report(true).await;
    }

    async fn modify_one(
        &mut self,
        client: &PanelClient,
        label: &str,
        service: &Service,
        volume_bytes: i64,
        time_days: i64,
    ) -> anyhow::Result<()> {
        let panel_userid = require_panel_userid(service)?;
        let username = service.username.clone();
        let current = client
            .get_user_by_id(panel_userid)
            .await
            .map_err(|err| anyhow::anyhow!(exception_detail(&err)))?;
        let current_limit = current.data_limit.unwrap_or(0);
        let current_expire = current
            .expire
            .as_ref()
            .map(|expire| expire.timestamp())
            .filter(|ts| *ts != 0);
        let new_limit =
            (volume_bytes != 0 && current_limit != 0).then(|| (current_limit + volume_bytes).max(0));
        let new_expire = current_expire
            .filter(|_| time_days != 0)
            .map(|expire| expire + time_days * 86400);
        if new_limit.is_none() && new_expire.is_none() {
            self.state.skipped += 1;
            self.state.processed += 1;
            return Ok(());
        }
        let modify = UserModify {
            data_limit: new_limit,
            expire: new_expire.map(Into::into),
            ..UserModify::default()
        };
        client
            .modify_user_by_id(panel_userid, &modify)
            .await
            .map_err(|err| anyhow::anyhow!(exception_detail(&err)))?;

        let mut fields: Vec<(&str, SqlValue)> = Vec::new();
        if let Some(limit) = new_limit {
            fields.push(("package_size", limit.into()));
        }
        if let Some(expire) = new_expire {
            fields.push(("expiration_time", expire.into()));
        }
        let (ok, error) = services_repo::update_service(&self.ctx.app.db, service.code, fields).await;
        if !ok {
            remember_issue(
                &mut self.issues,
                &tr(
                    "bulk_increase.issue_db",
                    &[("panel", &label), ("username", &username), ("error", &error)],
                ),
            );
            tracing::warn!("Failed to update service {} in database: {error}", service.code);
        }
        self.state.success += 1;
        self.state.processed += 1;
        if let Some(limit) = new_limit {
            self.state.total_volume_added += limit - current_limit;
        }
        if new_expire.is_some() {
            self.state.total_time_added += time_days;
        }
        if let Some(user_id) = service.id {
            self.state.affected_users.insert(user_id);
        }
        Ok(())
    }
}

pub async fn run_bulk_increase(
    ctx: &Ctx,
    panels: &[Panels],
    volume: Option<&str>,
    time_days_raw: Option<&str>,
    panel_text: &str,
    actor_id: Option<i64>,
) -> anyhow::Result<(BulkState, Vec<String>)> {
    run_bulk_increase_with_progress(ctx, panels, volume, time_days_raw, panel_text, actor_id, None).await
}

pub async fn run_bulk_increase_with_progress(
    ctx: &Ctx,
    panels: &[Panels],
    volume: Option<&str>,
    time_days_raw: Option<&str>,
    panel_text: &str,
    actor_id: Option<i64>,
    on_progress: Option<ProgressCallback>,
) -> anyhow::Result<(BulkState, Vec<String>)> {
    let volume_value = volume.map(str::parse::<f64>).transpose()?;
    let days_value = time_days_raw.map(str::parse::<i64>).transpose()?;
    let volume_bytes = volume_value.map_or(0, gigabytes_to_bytes);
    let time_days = days_value.unwrap_or(0);

    let jobs = load_panel_jobs(ctx, panels).await;
    let strategies = get_panel_strategies(&jobs).await;
    let bulk_panels = strategies.values().filter(|s| s.can_bulk).count();
    let manual_panels = panels.len().saturating_sub(bulk_panels);
    let operation = Operation {
        volume: volume_value,
        days: days_value,
        bulk_panels,
        manual_panels,
    };
    let total = jobs
        .iter()
        .map(|job| {
            let bulk = strategies.get(&job.panel.code).is_some_and(|s| s.can_bulk);
            job_valid_count(&job.services, bulk)
        })
        .sum();
    let mut run = BulkRun {
        ctx,
        state: BulkState {
            panel_text: panel_text.to_string(),
            panel_count: panels.len(),
            volume_text: volume_action(volume_value, DEFAULT_LANGUAGE),
            time_text: days_action(days_value, DEFAULT_LANGUAGE),
            mode_text: operation.mode_text(DEFAULT_LANGUAGE),
            total,
            current_panel: "-".into(),
            ..BulkState::default()
        },
        issues: Vec::new(),
        on_progress,
        last_report: None,
    };
    run.report(true).await;
    for PanelJob { panel, services, .. } in &jobs {
        let strategy = strategies.get(&panel.code).cloned().unwrap_or(Strategy {
            can_bulk: false,
            admin_id: None,
            reason: String::new(),
        });
        if strategy.can_bulk {
            run.process_with_bulk(panel, services, &strategy, volume_bytes, time_days)
                .await;
        } else {
            run.process_manually(panel, services, volume_bytes, time_days)
                .await;
        }
    }
    ctx.enqueue_log_markdown(
        log_type::OTHER,
        build_log_message(&run.state, operation, actor_id),
    )
    .await;
    Ok((run.state, run.issues))
}
