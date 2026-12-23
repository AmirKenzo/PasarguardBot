use std::collections::HashMap;

use futures_util::future::join_all;
use pgb_core::i18n::{Placeholder, fa_with};
use pgb_core::send_queue::Outgoing;
use pgb_core::time::now_secs;
use pgb_domain::models::{Panels, PendingConfig};
use pgb_domain::repo::pending_configs::{self, FoundConfig};
use pgb_domain::repo::{panels, services, user as user_repo};
use pgb_panel::PanelContact;
use pgb_panel::enums::UserStatus;
use pgb_telegram::format::escape_html;
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;

use super::feature_settings::feature_settings;
use crate::billing::panel_tools::panel_client;
use crate::lifecycle::{LOG_OTHER, panel_expired_auto_delete_enabled, panel_expired_grace_days};
use crate::payments::support::py_int;
use crate::{Ctx, LogText};

pub const FEATURE_CONFIG_IMPORT: &str = "config_import";
pub const MAX_DAYS: i64 = 30;
const DAY: i64 = 86_400;
const BATCH: i64 = 500;
const MAX_NAME_LENGTH: usize = 64;
const NAMES_PER_MESSAGE: usize = 50;

static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub total: usize,
    pub in_bot: usize,
    pub without_id: usize,
    pub bad_id: Vec<String>,
    pub other_owner: Vec<String>,
    pub expired: usize,
    pub unusable_name: usize,
}

impl ImportReport {
    fn waits_for_an_id(&self) -> bool {
        self.without_id > 0 || !self.bad_id.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct ImportRow {
    pub config: PendingConfig,
    pub started: bool,
    pub name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImportView {
    pub enabled: bool,
    pub report: ImportReport,
    pub new: usize,
    pub waiting: usize,
    pub last_id: i64,
    pub page: usize,
    pub pages: usize,
    pub rows: Vec<ImportRow>,
}

pub fn parse_telegram_id(text: &str) -> Option<i64> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    (digits && !text.starts_with('0'))
        .then(|| text.parse().ok())
        .flatten()
}

fn started_at(panel: &Panels) -> Option<i64> {
    let settings = feature_settings(panel);
    settings
        .get(FEATURE_CONFIG_IMPORT)?
        .get("started_at")
        .and_then(py_int)
}

pub fn import_enabled(panel: &Panels) -> bool {
    panel.kind().supports_config_import() && started_at(panel).is_some()
}

async fn save_started_at(ctx: &Ctx, panel_code: i64, at: Option<i64>) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let Some(panel) = panels::get_panel_by_code(db, panel_code).await? else {
        return Ok(());
    };
    let mut settings: Map<String, Value> = feature_settings(&panel);
    match at {
        Some(at) => settings.insert(FEATURE_CONFIG_IMPORT.into(), json!({ "started_at": at })),
        None => settings.remove(FEATURE_CONFIG_IMPORT),
    };
    let values = vec![("feature_settings", Value::Object(settings))];
    if !panels::update_panel(db, panel_code, values).await? {
        anyhow::bail!("cannot save the config import state of panel {panel_code}");
    }
    Ok(())
}

fn is_past_cleanup(panel: &Panels, contact: &PanelContact, now: i64) -> bool {
    let expire = contact.user.expire.as_ref().map_or(0, |at| at.timestamp());
    expire > 0
        && panel_expired_auto_delete_enabled(panel)
        && expire + panel_expired_grace_days(Some(panel)) * DAY <= now
}

#[derive(Default)]
struct Known {
    by_id: HashMap<i64, Option<i64>>,
    by_name: HashMap<String, Option<i64>>,
}

impl Known {
    async fn load(ctx: &Ctx, panel_code: i64) -> Self {
        let mut known = Self::default();
        let mut after = None;
        loop {
            let batch =
                services::get_all_services_by_panels_batch(&ctx.app.db, &[panel_code], BATCH, after).await;
            for row in &batch {
                if let Some(id) = row.panel_userid {
                    known.by_id.insert(id, row.id);
                }
                known.by_name.insert(row.username.to_lowercase(), row.id);
            }
            after = batch.last().map(|row| row.code);
            if (batch.len() as i64) < BATCH {
                return known;
            }
        }
    }

    fn owner(&self, contact: &PanelContact) -> Option<Option<i64>> {
        self.by_id
            .get(&contact.user.id)
            .or_else(|| self.by_name.get(&contact.user.username.to_lowercase()))
            .copied()
    }
}

fn sort_contacts(
    panel: &Panels,
    contacts: &[PanelContact],
    known: &Known,
    now: i64,
) -> (Vec<FoundConfig>, ImportReport) {
    let mut report = ImportReport {
        total: contacts.len(),
        ..ImportReport::default()
    };
    let mut found = Vec::new();
    for contact in contacts {
        let name = &contact.user.username;
        let telegram_id = contact.telegram_id.as_deref().map(parse_telegram_id);
        if let Some(owner) = known.owner(contact) {
            report.in_bot += 1;
            if matches!(telegram_id, Some(Some(id)) if owner != Some(id)) {
                report.other_owner.push(name.clone());
            }
            continue;
        }
        if is_past_cleanup(panel, contact, now) {
            report.expired += 1;
            continue;
        }
        if name.is_empty() || name.chars().count() > MAX_NAME_LENGTH {
            report.unusable_name += 1;
            continue;
        }
        match telegram_id {
            None => report.without_id += 1,
            Some(None) => report.bad_id.push(name.clone()),
            Some(Some(telegram_id)) => found.push(FoundConfig {
                panel_userid: contact.user.id,
                username: name.clone(),
                telegram_id,
            }),
        }
    }
    (found, report)
}

async fn scan(ctx: &Ctx, panel: &Panels) -> anyhow::Result<(ImportReport, u64)> {
    let contacts = panel_client(panel).list_contacts().await?;
    let known = Known::load(ctx, panel.code).await;
    let (found, report) = sort_contacts(panel, &contacts, &known, now_secs());
    let added = pending_configs::sync(&ctx.app.db, panel.code, &found).await?;
    Ok((report, added))
}

async fn import_row(ctx: &Ctx, panel: &Panels, row: &PendingConfig) -> anyhow::Result<bool> {
    let db = &ctx.app.db;
    let contact = match panel_client(panel).get_contact(row.panel_userid).await {
        Ok(contact) => Some(contact),
        Err(err) if err.is_not_found() => None,
        Err(err) => return Err(err.into()),
    };
    let now = now_secs();
    let contact = contact.filter(|contact| {
        contact.user.id == row.panel_userid
            && contact.user.username == row.username
            && contact.telegram_id.as_deref().and_then(parse_telegram_id) == Some(row.telegram_id)
            && !is_past_cleanup(panel, contact, now)
    });
    let mut tx = db.pool().begin().await?;
    let Some(contact) = contact else {
        pending_configs::remove(db, &mut tx, row.id).await?;
        tx.commit().await?;
        return Ok(false);
    };
    if !pending_configs::claim(db, &mut tx, row).await? {
        return Ok(false);
    }
    if services::config_exists(db, &mut tx, panel.code, row.panel_userid, &row.username).await? {
        tx.commit().await?;
        return Ok(false);
    }
    let user = &contact.user;
    let expiration = match user.status {
        UserStatus::OnHold => user.on_hold_expire_duration.map(|duration| now + duration),
        _ => user.expire.as_ref().map(|at| at.timestamp()),
    };
    services::insert_service(
        db,
        &mut tx,
        vec![
            ("username", row.username.as_str().into()),
            ("enable", true.into()),
            ("in_panel", panel.code.into()),
            ("panel_userid", row.panel_userid.into()),
            ("id", row.telegram_id.into()),
            ("package_size", user.data_limit.unwrap_or(0).into()),
            ("createtime", user.created_at.timestamp().into()),
            ("expiration_time", expiration.into()),
            ("ip_limit", user.hwid_limit.unwrap_or(0).into()),
        ],
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

async fn announce(ctx: &Ctx, panel: &Panels, owner: i64, names: &[String]) {
    let list = names
        .iter()
        .map(|name| format!("• <code>{}</code>", escape_html(name)))
        .collect::<Vec<_>>()
        .join("\n");
    let values: &[Placeholder<'_>] = &[
        ("count", &names.len()),
        ("configs", &list),
        ("user_id", &owner),
        ("panel", &escape_html(&panel.name)),
    ];
    let text = fa_with("service_notices.configs_added", values);
    ctx.enqueue_user(owner, Outgoing::html(text)).await;
    ctx.enqueue_log_text(LOG_OTHER, LogText::t("admin_logs.configs_added", values))
        .await;
}

async fn import_ready(ctx: &Ctx, panel: &Panels) -> anyhow::Result<usize> {
    let ready = pending_configs::list_ready(&ctx.app.db, panel.code).await?;
    let mut total = 0;
    for rows in ready.chunk_by(|a, b| a.telegram_id == b.telegram_id) {
        let mut names = Vec::new();
        let mut failure = None;
        for row in rows {
            match import_row(ctx, panel, row).await {
                Ok(true) => names.push(row.username.clone()),
                Ok(false) => {}
                Err(err) => {
                    failure = Some(err);
                    break;
                }
            }
        }
        if !names.is_empty() {
            total += names.len();
            for part in names.chunks(NAMES_PER_MESSAGE) {
                announce(ctx, panel, rows[0].telegram_id, part).await;
            }
        }
        if let Some(err) = failure {
            return Err(err);
        }
    }
    Ok(total)
}

async fn stop_locked(ctx: &Ctx, panel_code: i64) -> anyhow::Result<()> {
    save_started_at(ctx, panel_code, None).await?;
    pending_configs::clear(&ctx.app.db, panel_code).await?;
    Ok(())
}

async fn stop_if_done(ctx: &Ctx, panel: &Panels, report: &ImportReport) -> anyhow::Result<bool> {
    let Some(started_at) = started_at(panel) else {
        return Ok(false);
    };
    let waiting = pending_configs::list(&ctx.app.db, panel.code).await?.len();
    let left = waiting + report.without_id + report.bad_id.len();
    let done = waiting == 0 && !report.waits_for_an_id();
    let timed_out = now_secs() - started_at >= MAX_DAYS * DAY;
    if !done && !timed_out {
        return Ok(false);
    }
    stop_locked(ctx, panel.code).await?;
    let key = if done {
        "admin_logs.config_import_done"
    } else {
        "admin_logs.config_import_timed_out"
    };
    let values: &[Placeholder<'_>] = &[
        ("panel", &escape_html(&panel.name)),
        ("days", &MAX_DAYS),
        ("left", &left),
    ];
    ctx.enqueue_log_text(LOG_OTHER, LogText::t(key, values)).await;
    Ok(true)
}

async fn row_view(ctx: &Ctx, config: PendingConfig) -> ImportRow {
    let known = user_repo::read_user(&ctx.app.db, config.telegram_id).await;
    let started = matches!(known, Ok(Some(_)));
    let name = if started {
        ctx.tg.get_user(config.telegram_id).await.ok().map(|user| {
            let parts = [user.first_name, user.last_name];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
        })
    } else {
        None
    };
    ImportRow {
        config,
        started,
        name: name.filter(|name| !name.trim().is_empty()),
    }
}

pub async fn view(ctx: &Ctx, panel: &Panels, page: usize, per_page: usize) -> anyhow::Result<ImportView> {
    let (report, _) = {
        let _turn = ONE_AT_A_TIME.lock().await;
        scan(ctx, panel).await?
    };
    let configs = pending_configs::list(&ctx.app.db, panel.code).await?;
    let new = configs.iter().filter(|config| !config.approved).count();
    let pages = configs.len().div_ceil(per_page).max(1);
    let page = page.min(pages - 1);
    Ok(ImportView {
        enabled: import_enabled(panel),
        report,
        new,
        waiting: configs.len() - new,
        last_id: configs.iter().map(|config| config.id).max().unwrap_or(0),
        page,
        pages,
        rows: join_all(
            configs
                .into_iter()
                .skip(page * per_page)
                .take(per_page)
                .map(|config| row_view(ctx, config)),
        )
        .await,
    })
}

pub async fn approve(ctx: &Ctx, panel: &Panels, last_id: i64) -> anyhow::Result<usize> {
    let _turn = ONE_AT_A_TIME.lock().await;
    pending_configs::approve_up_to(&ctx.app.db, panel.code, last_id).await?;
    if !import_enabled(panel) {
        save_started_at(ctx, panel.code, Some(now_secs())).await?;
    }
    let added = import_ready(ctx, panel).await?;
    if let Some(panel) = panels::get_panel_by_code(&ctx.app.db, panel.code).await? {
        let (report, _) = scan(ctx, &panel).await?;
        stop_if_done(ctx, &panel, &report).await?;
    }
    Ok(added)
}

pub async fn stop(ctx: &Ctx, panel_code: i64) -> anyhow::Result<()> {
    let _turn = ONE_AT_A_TIME.lock().await;
    stop_locked(ctx, panel_code).await
}

async fn enabled_panels(ctx: &Ctx) -> anyhow::Result<Vec<Panels>> {
    let mut all = panels::get_all_panels(&ctx.app.db).await?;
    all.retain(import_enabled);
    Ok(all)
}

pub async fn import_approved_configs(ctx: &Ctx) -> anyhow::Result<()> {
    for panel in enabled_panels(ctx).await? {
        let _turn = ONE_AT_A_TIME.lock().await;
        if let Err(err) = import_ready(ctx, &panel).await {
            tracing::warn!("config import of panel {} is tried again: {err:#}", panel.code);
        }
    }
    Ok(())
}

pub async fn find_new_configs(ctx: &Ctx) -> anyhow::Result<()> {
    for panel in enabled_panels(ctx).await? {
        let _turn = ONE_AT_A_TIME.lock().await;
        let outcome = async {
            let (report, added) = scan(ctx, &panel).await?;
            if !stop_if_done(ctx, &panel, &report).await? && added > 0 {
                let values: &[Placeholder<'_>] = &[("panel", &escape_html(&panel.name)), ("count", &added)];
                ctx.enqueue_log_text(LOG_OTHER, LogText::t("admin_logs.configs_found", values))
                    .await;
            }
            anyhow::Ok(())
        };
        if let Err(err) = outcome.await {
            tracing::warn!("config import scan of panel {} failed: {err:#}", panel.code);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_numeric_id_is_an_owner() {
        assert_eq!(parse_telegram_id("1919"), Some(1919));
        assert_eq!(parse_telegram_id("7654321098"), Some(7_654_321_098));
        for text in [
            "",
            "0",
            "01919",
            "@ali",
            "ali",
            "1919 ",
            " 1919",
            "19 19",
            "-1001919",
            "+1919",
            "1919,2020",
            "1919.0",
            "\u{6f1}\u{6f9}\u{6f1}\u{6f9}",
            "99999999999999999999",
        ] {
            assert_eq!(parse_telegram_id(text), None, "{text:?}");
        }
    }
}
