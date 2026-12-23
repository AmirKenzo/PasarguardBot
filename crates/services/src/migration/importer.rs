use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;

use pgb_core::Db;
use pgb_core::i18n::fa_with;
use pgb_domain::crypto::encrypt_data;
use pgb_domain::db::{self, DbResult, Model, SqlValue, get_opt_i64_at, placeholders, quote};
use pgb_domain::models::{Service, User};
use pgb_domain::repo::{panels as panels_repo, secrets, services as services_repo};
use pgb_panel::auth::verify_panel_password;
use pgb_panel::client::GetUsersParams;
use pgb_panel::models::UsersResponse;
use pgb_panel::{Credential, PanelClient, PanelResult, PanelType};

use super::base::{ParsedMigration, ParsedPanel, ParsedService};
use crate::Ctx;
use crate::panels::auth::{Panel, authenticator, with_auth_retry};

const DB_BATCH_SIZE: usize = 500;
const PANEL_QUERY_CHUNK: usize = 100;
const MAX_ISSUES: usize = 20;

pub type ProgressFn<'a> =
    Option<&'a (dyn Fn(String) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync)>;

async fn report(progress: ProgressFn<'_>, text: String) {
    if let Some(callback) = progress {
        callback(text).await;
    }
}

fn unique_code(existing: &mut HashSet<i64>, low: i64, high: i64) -> anyhow::Result<i64> {
    for _ in 0..50 {
        let code = rand::random_range(low..=high);
        if existing.insert(code) {
            return Ok(code);
        }
    }
    anyhow::bail!("Could not allocate a unique code after 50 attempts.")
}

async fn existing_user_ids(db: &Db, telegram_ids: &[i64]) -> DbResult<HashSet<i64>> {
    let mut existing = HashSet::new();
    let table = quote(db.dialect(), User::TABLE);
    for batch in telegram_ids.chunks(DB_BATCH_SIZE) {
        let sql = format!(
            "SELECT id FROM {table} WHERE id IN ({})",
            placeholders(batch.len())
        );
        let sql = db.sql(&sql);
        let binds = batch.iter().map(|id| SqlValue::from(*id)).collect();
        let rows = db::bind_all(sqlx::query(&sql), binds)
            .fetch_all(db.pool())
            .await?;
        for row in &rows {
            if let Some(id) = get_opt_i64_at(row, 0)? {
                existing.insert(id);
            }
        }
    }
    Ok(existing)
}

async fn existing_service_codes(db: &Db) -> DbResult<HashSet<i64>> {
    let sql = format!("SELECT code FROM {}", quote(db.dialect(), Service::TABLE));
    let sql = db.sql(&sql);
    let rows = sqlx::query(&sql).fetch_all(db.pool()).await?;
    let mut codes = HashSet::new();
    for row in &rows {
        if let Some(code) = get_opt_i64_at(row, 0)? {
            codes.insert(code);
        }
    }
    Ok(codes)
}

async fn existing_panel_service_usernames(
    db: &Db,
    panel_code: i64,
    candidates: &[String],
) -> HashSet<String> {
    let mut existing = HashSet::new();
    for batch in candidates.chunks(DB_BATCH_SIZE) {
        let refs: Vec<&str> = batch.iter().map(String::as_str).collect();
        let rows = services_repo::get_services_by_panel_and_usernames(db, panel_code, &refs).await;
        existing.extend(rows.into_iter().map(|row| row.username));
    }
    existing
}

#[derive(Clone, Debug)]
pub struct MatchedUser {
    pub id: i64,
    pub active: bool,
    pub data_limit: Option<i64>,
    pub expire: Option<i64>,
}

enum LookupPanel {
    Db(Box<Panel>),
    Ephemeral(PanelClient),
}

async fn query_users(
    ctx: &Ctx,
    panel: &mut LookupPanel,
    params: &GetUsersParams,
) -> PanelResult<UsersResponse> {
    match panel {
        LookupPanel::Db(panel) => {
            with_auth_retry(ctx, panel, |client| {
                let params = params.clone();
                async move { client.get_users(&params).await }
            })
            .await
        }
        LookupPanel::Ephemeral(client) => client.get_users(params).await,
    }
}

async fn fetch_panel_users(
    ctx: &Ctx,
    panel: &mut LookupPanel,
    usernames: &[String],
) -> HashMap<String, MatchedUser> {
    let mut found = HashMap::new();
    for chunk in usernames.chunks(PANEL_QUERY_CHUNK) {
        let params = GetUsersParams {
            usernames: Some(chunk.to_vec()),
            limit: Some(chunk.len() as i64),
            ..GetUsersParams::default()
        };
        let response = match query_users(ctx, panel, &params).await {
            Ok(response) => response,
            Err(err) => {
                tracing::warn!("Migration: panel get_users chunk failed: {err}");
                continue;
            }
        };
        for user in response.users {
            found.insert(
                user.username.clone(),
                MatchedUser {
                    id: user.id,
                    active: user.status.as_str() == "active",
                    data_limit: user.data_limit,
                    expire: user
                        .expire
                        .as_ref()
                        .map(|value| value.timestamp())
                        .filter(|expire| *expire != 0),
                },
            );
        }
    }
    found
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelStatus {
    Existing,
    Ok,
    LoginFailed,
}

#[derive(Clone, Debug)]
pub struct ResolvedPanel {
    pub source_panel: ParsedPanel,
    pub services: Vec<ParsedService>,
    pub status: PanelStatus,
    pub db_panel_code: Option<i64>,
    pub token: Option<String>,
    pub login_error: Option<String>,
    pub already_in_db: HashSet<String>,
    pub matched_users: HashMap<String, MatchedUser>,
}

impl ResolvedPanel {
    pub fn services_dump_count(&self) -> usize {
        self.services.len()
    }

    pub fn services_matched_count(&self) -> usize {
        self.services
            .iter()
            .filter(|service| {
                service
                    .username_candidates
                    .iter()
                    .any(|c| self.already_in_db.contains(c))
                    || service
                        .username_candidates
                        .iter()
                        .any(|c| self.matched_users.contains_key(c))
            })
            .count()
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedMigration {
    pub parsed: ParsedMigration,
    pub users_new: usize,
    pub users_existing: usize,
    pub services_inactive_in_source: usize,
    pub panels: Vec<ResolvedPanel>,
}

impl ResolvedMigration {
    pub fn services_dump_total(&self) -> usize {
        self.panels.iter().map(ResolvedPanel::services_dump_count).sum()
    }

    pub fn services_matched_total(&self) -> usize {
        self.panels
            .iter()
            .map(ResolvedPanel::services_matched_count)
            .sum()
    }
}

async fn resolve_panel(
    ctx: &Ctx,
    source_panel: &ParsedPanel,
    services: Vec<ParsedService>,
    existing_by_url: &HashMap<String, Panel>,
) -> ResolvedPanel {
    let mut rp = ResolvedPanel {
        source_panel: source_panel.clone(),
        services,
        status: PanelStatus::LoginFailed,
        db_panel_code: None,
        token: None,
        login_error: None,
        already_in_db: HashSet::new(),
        matched_users: HashMap::new(),
    };

    let existing = existing_by_url
        .get(source_panel.base_url.trim_end_matches('/'))
        .cloned();
    let mut lookup = match existing {
        Some(panel) => {
            rp.status = PanelStatus::Existing;
            rp.db_panel_code = Some(panel.code());
            rp.token = Some(panel.cookie().to_string());
            LookupPanel::Db(Box::new(panel))
        }
        None => {
            let http = authenticator(ctx).http().clone();
            match verify_panel_password(
                http.clone(),
                &source_panel.base_url,
                &source_panel.username,
                &source_panel.password,
            )
            .await
            {
                Ok((_client, token)) => {
                    rp.status = PanelStatus::Ok;
                    let token = token.expose().to_string();
                    rp.token = Some(token.clone());
                    LookupPanel::Ephemeral(PanelClient::new(
                        PanelType::PasarGuard,
                        http,
                        &source_panel.base_url,
                        Credential::from_token(token),
                    ))
                }
                Err(err) => {
                    rp.login_error = Some(err.to_string());
                    return rp;
                }
            }
        }
    };

    if !rp.services.is_empty() {
        let all_candidates: Vec<String> = rp
            .services
            .iter()
            .flat_map(|service| service.username_candidates.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if let Some(code) = rp.db_panel_code {
            rp.already_in_db = existing_panel_service_usernames(&ctx.app.db, code, &all_candidates).await;
        }
        let to_query: Vec<String> = all_candidates
            .into_iter()
            .filter(|c| !rp.already_in_db.contains(c))
            .collect();
        if !to_query.is_empty() {
            rp.matched_users = fetch_panel_users(ctx, &mut lookup, &to_query).await;
        }
    }

    rp
}

pub async fn resolve_migration(
    ctx: &Ctx,
    parsed: ParsedMigration,
    progress: ProgressFn<'_>,
) -> anyhow::Result<ResolvedMigration> {
    let telegram_ids: Vec<i64> = parsed.users.iter().map(|u| u.telegram_id).collect();
    let existing_ids = existing_user_ids(&ctx.app.db, &telegram_ids).await?;
    let users_new = telegram_ids
        .iter()
        .filter(|id| !existing_ids.contains(id))
        .count();

    let active: Vec<&ParsedService> = parsed.services.iter().filter(|s| s.enabled).collect();
    let services_inactive_in_source = parsed.services.len() - active.len();

    let mut by_panel: HashMap<&str, Vec<ParsedService>> = HashMap::new();
    for service in &active {
        by_panel
            .entry(service.source_panel_id.as_str())
            .or_default()
            .push((*service).clone());
    }

    let existing_by_url: HashMap<String, Panel> = crate::panels::load_all_panels(ctx)
        .await?
        .into_iter()
        .map(|panel| (panel.base_url().trim_end_matches('/').to_string(), panel))
        .collect();

    let mut panels = Vec::with_capacity(parsed.panels.len());
    for source_panel in &parsed.panels {
        let services = by_panel
            .get(source_panel.source_id.as_str())
            .cloned()
            .unwrap_or_default();
        let rp = resolve_panel(ctx, source_panel, services, &existing_by_url).await;
        if rp.status == PanelStatus::LoginFailed {
            report(
                progress,
                fa_with("migration.login_failed", &[("url", &source_panel.base_url)]),
            )
            .await;
        } else {
            report(
                progress,
                fa_with(
                    "migration.services_found",
                    &[
                        ("panel", &source_panel.name),
                        ("matched", &rp.services_matched_count()),
                        ("total", &rp.services_dump_count()),
                    ],
                ),
            )
            .await;
        }
        panels.push(rp);
    }

    Ok(ResolvedMigration {
        users_existing: telegram_ids.len() - users_new,
        users_new,
        services_inactive_in_source,
        panels,
        parsed,
    })
}

#[derive(Clone, Debug, Default)]
pub struct ImportResult {
    pub users_created: usize,
    pub users_skipped: usize,
    pub panels_created: usize,
    pub panels_skipped_existing: usize,
    pub panels_failed_login: usize,
    pub services_created: usize,
    pub services_skipped_existing: usize,
    pub services_unmatched_on_panel: usize,
    pub services_inactive_in_source: usize,
    pub issues: Vec<String>,
}

impl ImportResult {
    pub fn add_issue(&mut self, text: String) {
        self.issues.push(text);
        if self.issues.len() > MAX_ISSUES {
            let excess = self.issues.len() - MAX_ISSUES;
            self.issues.drain(..excess);
        }
    }
}

fn new_user_values(id: i64, amount: i64, time_s: Option<i64>) -> Vec<(&'static str, SqlValue)> {
    vec![
        ("id", id.into()),
        ("amount", amount.into()),
        ("time_s", time_s.into()),
        ("language", "fa".into()),
        ("invite", 0i64.into()),
        ("tested", false.into()),
        ("safe_mode", false.into()),
    ]
}

async fn commit_users(
    ctx: &Ctx,
    resolved: &ResolvedMigration,
    result: &mut ImportResult,
    progress: ProgressFn<'_>,
) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let ids: Vec<i64> = resolved.parsed.users.iter().map(|u| u.telegram_id).collect();
    let existing = existing_user_ids(db, &ids).await?;
    let to_create: Vec<_> = resolved
        .parsed
        .users
        .iter()
        .filter(|u| !existing.contains(&u.telegram_id))
        .collect();
    result.users_skipped = resolved.parsed.users.len() - to_create.len();

    for batch in to_create.chunks(DB_BATCH_SIZE) {
        let mut tx = db.pool().begin().await?;
        for user in batch {
            db::insert::<User>(
                db,
                &mut tx,
                new_user_values(user.telegram_id, user.amount, user.time_s),
            )
            .await?;
        }
        tx.commit().await?;
        result.users_created += batch.len();
        report(
            progress,
            fa_with(
                "migration.users_imported",
                &[("done", &result.users_created), ("total", &to_create.len())],
            ),
        )
        .await;
    }
    Ok(())
}

async fn commit_panel(
    ctx: &Ctx,
    rp: &ResolvedPanel,
    existing_codes: &mut HashSet<i64>,
    result: &mut ImportResult,
    progress: ProgressFn<'_>,
) -> anyhow::Result<Option<i64>> {
    match rp.status {
        PanelStatus::Existing => {
            result.panels_skipped_existing += 1;
            return Ok(rp.db_panel_code);
        }
        PanelStatus::LoginFailed => {
            result.panels_failed_login += 1;
            result.add_issue(fa_with(
                "migration.panel_login_issue",
                &[
                    ("url", &rp.source_panel.base_url),
                    ("error", &rp.login_error.as_deref().unwrap_or("None")),
                ],
            ));
            return Ok(None);
        }
        PanelStatus::Ok => {}
    }

    let code = unique_code(existing_codes, 10000, 99999)?;
    let key = secrets::get_crypto_key()?;
    let panel = panels_repo::add_panel(
        &ctx.app.db,
        code,
        &rp.source_panel.name,
        Some(true),
        &rp.source_panel.base_url,
        &rp.source_panel.username,
        &encrypt_data(&rp.source_panel.password, &key),
        rp.token.as_deref().unwrap_or_default(),
        None,
        None,
        None,
        "password",
        PanelType::PasarGuard,
    )
    .await?;
    result.panels_created += 1;
    report(
        progress,
        fa_with("migration.panel_created", &[("url", &rp.source_panel.base_url)]),
    )
    .await;
    Ok(Some(panel.code))
}

async fn commit_services_for_panel(
    ctx: &Ctx,
    rp: &mut ResolvedPanel,
    panel_code: i64,
    existing_service_codes: &mut HashSet<i64>,
    result: &mut ImportResult,
    progress: ProgressFn<'_>,
) -> anyhow::Result<()> {
    let services = rp.services.clone();
    for service in &services {
        if service
            .username_candidates
            .iter()
            .any(|c| rp.already_in_db.contains(c))
        {
            result.services_skipped_existing += 1;
            continue;
        }

        let Some(matched_username) = service
            .username_candidates
            .iter()
            .find(|c| rp.matched_users.contains_key(*c))
            .cloned()
        else {
            result.services_unmatched_on_panel += 1;
            continue;
        };

        let matched = rp.matched_users[&matched_username].clone();
        let code = unique_code(existing_service_codes, 10000, 9_999_999)?;
        let (ok, msg) = services_repo::create_service(
            &ctx.app.db,
            vec![
                ("code", code.into()),
                ("username", matched_username.clone().into()),
                ("enable", matched.active.into()),
                ("in_panel", panel_code.into()),
                ("panel_userid", matched.id.into()),
                ("id", service.owner_id.into()),
                ("package_size", matched.data_limit.into()),
                ("createtime", service.created_at.into()),
                ("expiration_time", matched.expire.into()),
            ],
        )
        .await?;
        if !ok {
            result.add_issue(fa_with(
                "migration.service_issue",
                &[("username", &matched_username), ("error", &msg)],
            ));
            continue;
        }

        rp.already_in_db.insert(matched_username);
        result.services_created += 1;
        if result.services_created.is_multiple_of(200) {
            report(
                progress,
                fa_with(
                    "migration.services_imported",
                    &[("count", &result.services_created)],
                ),
            )
            .await;
        }
    }
    Ok(())
}

pub async fn commit_migration(
    ctx: &Ctx,
    mut resolved: ResolvedMigration,
    progress: ProgressFn<'_>,
) -> anyhow::Result<ImportResult> {
    let mut result = ImportResult {
        services_inactive_in_source: resolved.services_inactive_in_source,
        ..ImportResult::default()
    };
    commit_users(ctx, &resolved, &mut result, progress).await?;

    let mut service_codes = existing_service_codes(&ctx.app.db).await?;
    let mut panel_codes: HashSet<i64> = panels_repo::get_all_panels(&ctx.app.db)
        .await?
        .into_iter()
        .map(|panel| panel.code)
        .collect();

    for rp in &mut resolved.panels {
        let panel_code = commit_panel(ctx, rp, &mut panel_codes, &mut result, progress).await?;
        if let Some(code) = panel_code {
            commit_services_for_panel(ctx, rp, code, &mut service_codes, &mut result, progress).await?;
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::run;

    #[test]
    fn panel_user_without_a_time_limit_has_no_expiry() {
        run(|w| async move {
            for (id, username, expire) in [
                (1, "none", None),
                (2, "zero", Some(0)),
                (3, "timed", Some(2_000_000_000)),
            ] {
                let user = serde_json::json!({
                    "id": id, "username": username, "status": "active", "used_traffic": 0,
                    "created_at": "2026-01-01T00:00:00Z", "expire": expire,
                });
                w.panel.state().users.insert(id, user);
            }
            let panel = pgb_domain::repo::panels::get_panel_by_code(w.db(), 1)
                .await
                .unwrap()
                .unwrap();
            let mut panel = LookupPanel::Db(Box::new(Panel::new(panel)));
            let names = ["none", "zero", "timed"].map(String::from);
            let found = fetch_panel_users(&w.ctx, &mut panel, &names).await;
            assert_eq!(
                names.map(|name| found[&name].expire),
                [None, None, Some(2_000_000_000)]
            );
        });
    }
}
