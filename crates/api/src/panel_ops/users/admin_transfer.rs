use pgb_core::i18n::{fa, fa_with};
use pgb_services::LogText;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use indexmap::IndexMap;
use parking_lot::Mutex;
use pgb_core::time::now_secs;
use pgb_domain::db::SqlValue;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::log_channels;
use pgb_domain::repo::services::{self as services_repo, ServiceLookup};
use pgb_panel::PanelError;
use pgb_panel::client::{GetAdminsParams, GetUsersParams};
use pgb_panel::models::{AdminDetails, BulkUsersSetOwner, PermissionValue, UserResponse};
use pgb_services::Ctx;
use pgb_services::panels::Panel;
use pgb_services::panels::auth::with_auth_retry;
use pgb_telegram::client::{FileMessage, FileSource};
use pgb_telegram::{ParseMode, TextMessage};
use rand::Rng;

const USERS_PAGE_SIZE: i64 = 500;
const ADMIN_PAGE_SIZE: i64 = 300;
const SET_OWNER_CHUNK: usize = 100;
const DB_BATCH_SIZE: usize = 500;
const JOB_TTL_SECONDS: i64 = 6 * 3600;
const MAX_CONFLICTS_PREVIEW: usize = 200;
const ACTIVE_STATUS: &str = "active";
const SCOPE_ALL: i64 = 2;

#[derive(Debug)]
pub enum TransferError {
    Refused(String),
    Internal(anyhow::Error),
}

impl std::fmt::Display for TransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(message) => f.write_str(message),
            Self::Internal(err) => write!(f, "{err:#}"),
        }
    }
}

impl From<PanelError> for TransferError {
    fn from(err: PanelError) -> Self {
        Self::Internal(err.into())
    }
}

type Result<T> = std::result::Result<T, TransferError>;

fn refused<T>(message: &str) -> Result<T> {
    Err(TransferError::Refused(message.to_string()))
}

fn scope_is_all(value: Option<PermissionValue>) -> bool {
    match value {
        Some(PermissionValue::Bool(flag)) => flag,
        Some(PermissionValue::Scope(scope)) => scope.as_i64() == SCOPE_ALL,
        None => false,
    }
}

async fn current_admin(ctx: &Ctx, panel: &mut Panel) -> Result<AdminDetails> {
    let me = match with_auth_retry(ctx, panel, |client| async move {
        client.pasarguard()?.get_current_admin().await
    })
    .await
    {
        Ok(me) => me,
        Err(err) => {
            tracing::error!(
                "admin transfer: access check failed panel={}: {err}",
                panel.code()
            );
            return refused(fa("api_admin_transfer.access_check_failed"));
        }
    };
    if me
        .role
        .as_ref()
        .is_some_and(|role| role.is_owner.unwrap_or(false))
    {
        return Ok(me);
    }
    let permissions = me.role.as_ref().and_then(|role| role.permissions.as_ref());
    let users = permissions.and_then(|perms| perms.users.as_ref());
    let admins = permissions.and_then(|perms| perms.admins.as_ref());
    let full_access = users.is_some_and(|users| scope_is_all(users.set_owner) && scope_is_all(users.read))
        && admins.is_some_and(|admins| admins.read.unwrap_or(false));
    if !full_access {
        return refused(fa("api_admin_transfer.bot_admin_lacks_access"));
    }
    Ok(me)
}

async fn check_transfer_access(ctx: &Ctx, panel: &mut Panel) -> Result<String> {
    Ok(current_admin(ctx, panel).await?.username)
}

async fn list_panel_admins(
    ctx: &Ctx,
    panel: &mut Panel,
    usernames: Option<&HashSet<String>>,
) -> std::result::Result<Vec<AdminDetails>, PanelError> {
    let wanted: HashSet<String> = usernames
        .map(|names| {
            names
                .iter()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect()
        })
        .unwrap_or_default();
    with_auth_retry(ctx, panel, |client| {
        let wanted = wanted.clone();
        async move {
            let mut admins = Vec::new();
            let mut matched: HashSet<String> = HashSet::new();
            let mut offset = 0;
            loop {
                let params = GetAdminsParams {
                    offset: Some(offset),
                    limit: Some(ADMIN_PAGE_SIZE),
                    ..GetAdminsParams::default()
                };
                let resp = client.pasarguard()?.get_admins(&params).await?;
                if resp.admins.is_empty() {
                    break;
                }
                let page_len = resp.admins.len() as i64;
                for admin in resp.admins {
                    let name = admin.username.trim().to_string();
                    if !wanted.is_empty() && !wanted.contains(&name) {
                        continue;
                    }
                    if !name.is_empty() {
                        matched.insert(name);
                    }
                    admins.push(admin);
                }
                if !wanted.is_empty() && wanted.is_subset(&matched) {
                    break;
                }
                offset += ADMIN_PAGE_SIZE;
                if (resp.total > 0 && offset >= resp.total) || page_len < ADMIN_PAGE_SIZE {
                    break;
                }
            }
            Ok(admins)
        }
    })
    .await
}

async fn fetch_admin_users(
    ctx: &Ctx,
    panel: &mut Panel,
    admin_username: &str,
) -> std::result::Result<Vec<UserResponse>, PanelError> {
    let admin_username = admin_username.to_string();
    with_auth_retry(ctx, panel, |client| {
        let admin_username = admin_username.clone();
        async move {
            let mut users: IndexMap<i64, UserResponse> = IndexMap::new();
            let mut offset = 0;
            loop {
                let params = GetUsersParams {
                    admin: Some(vec![admin_username.clone()]),
                    offset: Some(offset),
                    limit: Some(USERS_PAGE_SIZE),
                    ..GetUsersParams::default()
                };
                let resp = client.get_users(&params).await?;
                let page_len = resp.users.len() as i64;
                for user in resp.users {
                    if let Some(owner) = user.admin.as_ref()
                        && owner.username != admin_username
                    {
                        continue;
                    }
                    users.insert(user.id, user);
                }
                offset += USERS_PAGE_SIZE;
                if page_len == 0 || page_len < USERS_PAGE_SIZE || (resp.total != 0 && offset >= resp.total) {
                    break;
                }
            }
            Ok(users.into_values().collect())
        }
    })
    .await
}

fn status(user: &UserResponse) -> &'static str {
    user.status.as_str()
}

fn expire_ts(user: &UserResponse) -> Option<i64> {
    user.expire
        .as_ref()
        .map(|value| value.timestamp())
        .filter(|ts| *ts != 0)
}

fn unlimited_reason(user: &UserResponse) -> Option<&'static str> {
    let no_volume = user.data_limit.unwrap_or(0) <= 0;
    let no_expiry = expire_ts(user).is_none();
    match (no_volume, no_expiry) {
        (true, true) => Some("unlimited volume and time"),
        (true, false) => Some("unlimited volume"),
        (false, true) => Some("unlimited time"),
        _ => None,
    }
}

fn reset_strategy(user: &UserResponse) -> String {
    user.data_limit_reset_strategy
        .as_ref()
        .map(|strategy| strategy.as_str().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "no_reset".to_string())
}

async fn existing_services(ctx: &Ctx, panel_code: i64, usernames: &[String]) -> HashMap<String, Service> {
    let mut found = HashMap::new();
    for chunk in usernames.chunks(DB_BATCH_SIZE) {
        let names: Vec<&str> = chunk.iter().map(String::as_str).collect();
        let rows = services_repo::get_services_by_panel_and_usernames(&ctx.app.db, panel_code, &names).await;
        for row in rows {
            found.insert(row.username.clone(), row);
        }
    }
    found
}

pub struct AdminOption {
    pub username: String,
    pub total_users: i64,
    pub status: String,
    pub note: Option<String>,
    pub suggested: bool,
}

pub async fn list_transfer_admins(
    ctx: &Ctx,
    panel: &Panels,
    telegram_id: i64,
) -> Result<(String, Vec<AdminOption>)> {
    let mut panel = Panel::new(panel.clone());
    let current = check_transfer_access(ctx, &mut panel).await?;
    let admins = list_panel_admins(ctx, &mut panel, None).await?;
    let mut options = Vec::new();
    for admin in admins {
        let username = admin.username.trim().to_string();
        if username.is_empty() || username == current {
            continue;
        }
        let note = admin
            .note
            .as_deref()
            .map(str::trim)
            .filter(|note| !note.is_empty())
            .map(str::to_string);
        let suggested = note.as_deref() == Some(telegram_id.to_string().as_str())
            || admin.telegram_id == Some(telegram_id);
        options.push(AdminOption {
            username,
            total_users: admin.total_users.unwrap_or(0),
            status: admin
                .status
                .as_ref()
                .map(|status| status.as_str().to_string())
                .unwrap_or_default(),
            note,
            suggested,
        });
    }
    options.sort_by(|a, b| {
        (!a.suggested, -a.total_users, a.username.to_lowercase()).cmp(&(
            !b.suggested,
            -b.total_users,
            b.username.to_lowercase(),
        ))
    });
    Ok((current, options))
}

pub struct TransferPreview {
    pub target_admin: String,
    pub total_users: i64,
    pub status_counts: Vec<(String, i64)>,
    pub active_users: i64,
    pub will_create: i64,
    pub already_linked: i64,
    pub conflicts: Vec<(String, i64)>,
    pub conflicts_total: i64,
    pub unlimited_total: i64,
    pub unlimited: Vec<(String, String)>,
    pub active_used_traffic: i64,
    pub active_data_limit: i64,
}

fn validate_admins(source_admin: &str, target_admin: &str) -> Result<(String, String)> {
    let source = source_admin.trim().to_string();
    let target = target_admin.trim().to_string();
    if source.is_empty() {
        return refused(fa("api_admin_transfer.source_required"));
    }
    if target.is_empty() {
        return refused(fa("api_admin_transfer.target_unknown"));
    }
    if source == target {
        return refused(fa("api_admin_transfer.same_admin"));
    }
    Ok((source, target))
}

async fn resolve_admins(
    ctx: &Ctx,
    panel: &mut Panel,
    source_admin: &str,
    target_admin: Option<&str>,
) -> Result<(String, String)> {
    let current = check_transfer_access(ctx, panel).await?;
    let target = target_admin
        .map(str::trim)
        .filter(|target| !target.is_empty())
        .unwrap_or(&current)
        .to_string();
    let (source, target) = validate_admins(source_admin, &target)?;
    if target != current {
        let wanted = HashSet::from([target.clone()]);
        let admins = list_panel_admins(ctx, panel, Some(&wanted)).await?;
        if !admins.iter().any(|admin| admin.username == target) {
            return refused(fa("api_admin_transfer.target_not_found"));
        }
    }
    Ok((source, target))
}

pub async fn build_preview(
    ctx: &Ctx,
    panel: &Panels,
    telegram_id: i64,
    source_admin: &str,
    target_admin: Option<&str>,
) -> Result<TransferPreview> {
    let mut panel = Panel::new(panel.clone());
    let (source, target) = resolve_admins(ctx, &mut panel, source_admin, target_admin).await?;
    let users = fetch_admin_users(ctx, &mut panel, &source).await?;
    let mut status_counts: IndexMap<String, i64> = IndexMap::new();
    for user in &users {
        let name = match status(user) {
            "" => "unknown",
            other => other,
        };
        *status_counts.entry(name.to_string()).or_insert(0) += 1;
    }
    let active: Vec<&UserResponse> = users
        .iter()
        .filter(|user| status(user) == ACTIVE_STATUS)
        .collect();
    let names: Vec<String> = active.iter().map(|user| user.username.clone()).collect();
    let existing = existing_services(ctx, panel.code(), &names).await;

    let (mut will_create, mut already_linked, mut used, mut limit) = (0, 0, 0, 0);
    let mut conflicts = Vec::new();
    let mut unlimited = Vec::new();
    for user in &active {
        if let Some(reason) = unlimited_reason(user) {
            unlimited.push((user.username.clone(), reason.to_string()));
            continue;
        }
        match existing.get(&user.username) {
            None => will_create += 1,
            Some(row) if row.id.unwrap_or(0) == telegram_id => already_linked += 1,
            Some(row) => {
                conflicts.push((user.username.clone(), row.id.unwrap_or(0)));
                continue;
            }
        }
        used += user.used_traffic;
        limit += user.data_limit.unwrap_or(0);
    }
    let conflicts_total = conflicts.len() as i64;
    let unlimited_total = unlimited.len() as i64;
    conflicts.truncate(MAX_CONFLICTS_PREVIEW);
    unlimited.truncate(MAX_CONFLICTS_PREVIEW);
    Ok(TransferPreview {
        target_admin: target,
        total_users: users.len() as i64,
        status_counts: status_counts.into_iter().collect(),
        active_users: active.len() as i64,
        will_create,
        already_linked,
        conflicts,
        conflicts_total,
        unlimited_total,
        unlimited,
        active_used_traffic: used,
        active_data_limit: limit,
    })
}

#[derive(Clone)]
pub struct JobRow {
    pub username: String,
    pub panel_user_id: i64,
    pub result: String,
    pub reason: Option<String>,
    pub service_code: Option<i64>,
}

impl JobRow {
    fn new(username: &str, panel_user_id: i64, result: &str, reason: Option<String>) -> Self {
        Self {
            username: username.to_string(),
            panel_user_id,
            result: result.to_string(),
            reason,
            service_code: None,
        }
    }

    fn with_code(mut self, code: i64) -> Self {
        self.service_code = Some(code);
        self
    }
}

struct TransferJob {
    id: String,
    panel_code: i64,
    panel_name: String,
    telegram_id: i64,
    source_admin: String,
    target_admin: String,
    actor_id: i64,
    notify: bool,
    state: String,
    phase: String,
    total: i64,
    processed: i64,
    skipped_inactive: i64,
    remaining_active_on_source: Option<i64>,
    error: Option<String>,
    started_at: i64,
    finished_at: Option<i64>,
    rows: Vec<JobRow>,
}

impl TransferJob {
    fn counts(&self) -> IndexMap<String, i64> {
        let mut counts = IndexMap::new();
        for row in &self.rows {
            *counts.entry(row.result.clone()).or_insert(0) += 1;
        }
        counts
    }

    fn push(&mut self, row: JobRow) {
        self.rows.push(row);
        self.processed += 1;
    }
}

pub struct JobView {
    pub state: String,
    pub phase: String,
    pub total: i64,
    pub processed: i64,
    pub skipped_inactive: i64,
    pub remaining_active_on_source: Option<i64>,
    pub counts: Vec<(String, i64)>,
    pub source_admin: String,
    pub target_admin: String,
    pub panel_name: String,
    pub error: Option<String>,
    pub rows: Vec<JobRow>,
}

type SharedJob = Arc<Mutex<TransferJob>>;

static JOBS: LazyLock<Mutex<HashMap<String, SharedJob>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static RUNNING: LazyLock<Mutex<HashSet<(i64, String)>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

fn prune_jobs() {
    let cutoff = now_secs() - JOB_TTL_SECONDS;
    JOBS.lock().retain(|_, job| {
        let job = job.lock();
        !job.finished_at.is_some_and(|finished| finished < cutoff)
    });
}

pub fn get_job(job_id: &str) -> Option<JobView> {
    let job = JOBS.lock().get(job_id).cloned()?;
    let job = job.lock();
    Some(JobView {
        state: job.state.clone(),
        phase: job.phase.clone(),
        total: job.total,
        processed: job.processed,
        skipped_inactive: job.skipped_inactive,
        remaining_active_on_source: job.remaining_active_on_source,
        counts: job.counts().into_iter().collect(),
        source_admin: job.source_admin.clone(),
        target_admin: job.target_admin.clone(),
        panel_name: job.panel_name.clone(),
        error: job.error.clone(),
        rows: job.rows.clone(),
    })
}

pub struct StartedJob {
    pub id: String,
    pub source_admin: String,
    pub target_admin: String,
}

fn new_job_id() -> String {
    let bytes: [u8; 16] = rand::rng().random();
    hex::encode(bytes)
}

pub async fn start_transfer(
    ctx: &Ctx,
    panel: &Panels,
    telegram_id: i64,
    source_admin: &str,
    target_admin: Option<&str>,
    actor_id: i64,
    notify: bool,
) -> Result<StartedJob> {
    let mut panel = Panel::new(panel.clone());
    let (source, target) = resolve_admins(ctx, &mut panel, source_admin, target_admin).await?;
    let key = (panel.code(), source.clone());
    if !RUNNING.lock().insert(key.clone()) {
        return refused(fa("api_admin_transfer.already_running"));
    }
    prune_jobs();
    let id = new_job_id();
    let job = Arc::new(Mutex::new(TransferJob {
        id: id.clone(),
        panel_code: panel.code(),
        panel_name: panel.name().to_string(),
        telegram_id,
        source_admin: source.clone(),
        target_admin: target.clone(),
        actor_id,
        notify,
        state: "running".into(),
        phase: "fetch".into(),
        total: 0,
        processed: 0,
        skipped_inactive: 0,
        remaining_active_on_source: None,
        error: None,
        started_at: now_secs(),
        finished_at: None,
        rows: Vec::new(),
    }));
    JOBS.lock().insert(id.clone(), Arc::clone(&job));
    let ctx = ctx.clone();
    tokio::spawn(async move { run_job(ctx, panel, job, key).await });
    Ok(StartedJob {
        id,
        source_admin: source,
        target_admin: target,
    })
}

async fn run_job(ctx: Ctx, mut panel: Panel, job: SharedJob, key: (i64, String)) {
    let result = execute(&ctx, &mut panel, &job).await;
    {
        let mut job = job.lock();
        match result {
            Ok(()) => job.state = "done".into(),
            Err(err) => {
                tracing::error!("admin transfer job {} failed: {err:#}", job.id);
                job.state = "error".into();
                job.error = Some(fa("api_admin_transfer.stopped_by_error").into());
            }
        }
        job.finished_at = Some(now_secs());
    }
    RUNNING.lock().remove(&key);
    report(&ctx, &job).await;
}

fn status_error(err: &PanelError) -> String {
    match err.status() {
        Some(code) => {
            let body: String = err.body().unwrap_or("").trim().chars().take(200).collect();
            if body.is_empty() {
                format!("HTTP {code}")
            } else {
                format!("HTTP {code}: {body}")
            }
        }
        None => err.to_string().chars().take(200).collect(),
    }
}

async fn set_owner_chunk(
    ctx: &Ctx,
    panel: &mut Panel,
    users: &[&UserResponse],
    target: &str,
) -> HashMap<i64, Option<String>> {
    let ids: Vec<i64> = users.iter().map(|user| user.id).collect();
    let by_username: HashMap<&str, i64> = users
        .iter()
        .map(|user| (user.username.as_str(), user.id))
        .collect();
    let bulk = BulkUsersSetOwner {
        ids: Some(ids.clone()),
        admin_username: target.to_string(),
        extra: Default::default(),
    };
    let moved: HashSet<i64> = match with_auth_retry(ctx, panel, |client| {
        let bulk = bulk.clone();
        async move { client.pasarguard()?.bulk_set_owner(&bulk).await }
    })
    .await
    {
        Ok(resp) => resp
            .users
            .iter()
            .filter_map(|name| by_username.get(name.as_str()).copied())
            .collect(),
        Err(err) => {
            tracing::warn!("admin transfer: bulk_set_owner chunk failed, falling back: {err}");
            HashSet::new()
        }
    };

    let mut outcome = HashMap::new();
    for user_id in ids {
        if moved.contains(&user_id) {
            outcome.insert(user_id, None);
            continue;
        }
        let result = with_auth_retry(ctx, panel, |client| async move {
            client.pasarguard()?.set_owner_by_id(user_id, target).await
        })
        .await;
        outcome.insert(user_id, result.err().map(|err| status_error(&err)));
    }
    outcome
}

async fn new_service_code(ctx: &Ctx, taken: &mut HashSet<i64>) -> Option<i64> {
    for _ in 0..50 {
        let code = rand::rng().random_range(10_000..=9_999_999);
        if taken.contains(&code) {
            continue;
        }
        if let ServiceLookup::Missing(_) = services_repo::get_service(&ctx.app.db, code).await {
            taken.insert(code);
            return Some(code);
        }
    }
    None
}

async fn create_service(
    ctx: &Ctx,
    panel_code: i64,
    telegram_id: i64,
    user: &UserResponse,
    taken: &mut HashSet<i64>,
) -> std::result::Result<i64, String> {
    let Some(code) = new_service_code(ctx, taken).await else {
        return Err("Could not allocate a unique service code.".into());
    };
    let data_limit = user.data_limit.unwrap_or(0);
    let created_at = user.created_at.timestamp();
    let values: Vec<(&str, SqlValue)> = vec![
        ("code", code.into()),
        ("username", user.username.clone().into()),
        ("enable", true.into()),
        ("in_panel", panel_code.into()),
        ("panel_userid", user.id.into()),
        ("id", telegram_id.into()),
        (
            "package_size",
            SqlValue::Int((data_limit != 0).then_some(data_limit)),
        ),
        (
            "createtime",
            (if created_at != 0 { created_at } else { now_secs() }).into(),
        ),
        ("expiration_time", SqlValue::Int(expire_ts(user))),
        ("data_limit_reset_strategy", reset_strategy(user).into()),
        ("ip_limit", 0i64.into()),
        ("is_test", false.into()),
    ];
    match services_repo::create_service(&ctx.app.db, values).await {
        Ok((true, _)) => Ok(code),
        Ok((false, message)) => Err(message.chars().take(200).collect()),
        Err(err) => Err(err.to_string().chars().take(200).collect()),
    }
}

async fn execute(ctx: &Ctx, panel: &mut Panel, job: &SharedJob) -> anyhow::Result<()> {
    let (source, target, panel_code, telegram_id) = {
        let job = job.lock();
        (
            job.source_admin.clone(),
            job.target_admin.clone(),
            job.panel_code,
            job.telegram_id,
        )
    };
    let users = fetch_admin_users(ctx, panel, &source).await?;
    let active: Vec<&UserResponse> = users
        .iter()
        .filter(|user| status(user) == ACTIVE_STATUS)
        .collect();
    {
        let mut job = job.lock();
        job.skipped_inactive = (users.len() - active.len()) as i64;
        job.total = active.len() as i64;
        job.phase = "check".into();
    }
    let names: Vec<String> = active.iter().map(|user| user.username.clone()).collect();
    let existing = existing_services(ctx, panel_code, &names).await;
    let mut to_move: Vec<&UserResponse> = Vec::new();
    for user in &active {
        if let Some(reason) = unlimited_reason(user) {
            job.lock().push(JobRow::new(
                &user.username,
                user.id,
                "unlimited",
                Some(reason.to_string()),
            ));
            continue;
        }
        if let Some(row) = existing.get(&user.username)
            && row.id.unwrap_or(0) != telegram_id
        {
            job.lock().push(
                JobRow::new(
                    &user.username,
                    user.id,
                    "conflict",
                    Some(format!("already linked to {} in the bot", row.id.unwrap_or(0))),
                )
                .with_code(row.code),
            );
            continue;
        }
        to_move.push(user);
    }

    job.lock().phase = "transfer".into();
    let mut taken = HashSet::new();
    for chunk in to_move.chunks(SET_OWNER_CHUNK) {
        let outcome = set_owner_chunk(ctx, panel, chunk, &target).await;
        for user in chunk {
            let error = outcome
                .get(&user.id)
                .cloned()
                .unwrap_or_else(|| Some("no response".into()));
            let row = if let Some(error) = error {
                JobRow::new(&user.username, user.id, "failed", Some(error))
            } else if let Some(row) = existing.get(&user.username) {
                JobRow::new(&user.username, user.id, "moved_linked", None).with_code(row.code)
            } else {
                match create_service(ctx, panel_code, telegram_id, user, &mut taken).await {
                    Ok(code) => JobRow::new(&user.username, user.id, "moved", None).with_code(code),
                    Err(db_error) => JobRow::new(&user.username, user.id, "moved_no_record", Some(db_error)),
                }
            };
            job.lock().push(row);
        }
    }

    job.lock().phase = "verify".into();
    match fetch_admin_users(ctx, panel, &source).await {
        Ok(remaining) => {
            let count = remaining
                .iter()
                .filter(|user| status(user) == ACTIVE_STATUS && unlimited_reason(user).is_none())
                .count();
            job.lock().remaining_active_on_source = Some(count as i64);
        }
        Err(err) => tracing::warn!("admin transfer: verification fetch failed: {err}"),
    }
    job.lock().phase = "done".into();
    Ok(())
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn job_csv(job: &TransferJob) -> String {
    let mut out = String::from("username,panel_user_id,result,service_code,reason\r\n");
    for row in &job.rows {
        let fields = [
            csv_field(&row.username),
            row.panel_user_id.to_string(),
            csv_field(&row.result),
            row.service_code
                .filter(|code| *code != 0)
                .map(|code| code.to_string())
                .unwrap_or_default(),
            csv_field(row.reason.as_deref().unwrap_or("")),
        ];
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out
}

fn summary_log(job: &TransferJob) -> LogText {
    let counts = job.counts();
    let count = |key: &str| counts.get(key).copied().unwrap_or(0);
    let mut log = LogText::t(
        "admin_logs.admin_transfer",
        &[
            ("actor_id", &job.actor_id),
            ("user_id", &job.telegram_id),
            ("panel_code", &job.panel_code),
            ("source", &job.source_admin),
            ("target", &job.target_admin),
            ("active", &job.total),
            ("inactive", &job.skipped_inactive),
            (
                "moved",
                &(count("moved") + count("moved_linked") + count("moved_no_record")),
            ),
            ("new", &count("moved")),
            ("linked", &count("moved_linked")),
            ("unsaved", &count("moved_no_record")),
            ("failed", &count("failed")),
            ("conflict", &count("conflict")),
            ("unlimited", &count("unlimited")),
            ("panel", &job.panel_name),
        ],
    );
    if let Some(remaining) = job.remaining_active_on_source {
        log.append(&LogText::t(
            "admin_logs.admin_transfer_remaining",
            &[("count", &remaining)],
        ));
    }
    if let Some(error) = &job.error {
        log.append(&LogText::t(
            "admin_logs.admin_transfer_error",
            &[("error", error)],
        ));
    }
    log
}

async fn report(ctx: &Ctx, job: &SharedJob) {
    let (csv, caption, file_name, job_id, notify, telegram_id, panel_name, counts) = {
        let job = job.lock();
        (
            job_csv(&job),
            summary_log(&job),
            format!(
                "admin_transfer_{}_{}_{}.csv",
                job.panel_code, job.source_admin, job.started_at
            ),
            job.id.clone(),
            job.notify,
            job.telegram_id,
            job.panel_name.clone(),
            job.counts(),
        )
    };
    let sent: anyhow::Result<()> = async {
        let mut data = vec![0xEF, 0xBB, 0xBF];
        data.extend_from_slice(csv.as_bytes());
        let target =
            log_channels::resolve_send_target(&ctx.app.db, "other", ctx.app.config.log_channel).await?;
        if let Some((chat_id, topic_id)) = target {
            let mut message = FileMessage::new(
                FileSource::Bytes {
                    name: Some(file_name),
                    data: Arc::new(data),
                },
                ctx.render_log_caption(caption).await,
                ParseMode::Html,
            );
            message.reply_to = topic_id.and_then(|topic| i32::try_from(topic).ok());
            ctx.tg.send_file(chat_id, &message).await?;
        }
        Ok(())
    }
    .await;
    if let Err(err) = sent {
        tracing::error!("admin transfer: log report failed job={job_id}: {err:#}");
    }

    if !notify {
        return;
    }
    let moved = counts.get("moved").copied().unwrap_or(0) + counts.get("moved_linked").copied().unwrap_or(0);
    if moved <= 0 {
        return;
    }
    let user_text = fa_with(
        "api_admin_transfer.user_notice",
        &[("moved", &moved), ("panel_name", &panel_name)],
    );
    let message = TextMessage::new(user_text, ParseMode::Markdown);
    if let Err(err) = ctx.tg.send_message(telegram_id, &message).await {
        tracing::warn!("admin transfer: user notify failed tg={telegram_id}: {err}");
    }
}
