use pgb_core::i18n::{fa, fa_with};
use pgb_domain::crypto::encrypt_data;
use pgb_domain::format::conversions::day_to_timestamp;
use pgb_domain::format::{DateInput, PyNum, format_size, time_date, timestamp_to_persian_expiry};
use pgb_domain::models::{Panels, ResellerAccount};
use pgb_domain::pyfmt::json_dumps_unicode;
use pgb_domain::repo::{
    panels as panels_repo, reseller_accounts, reseller_plans, secrets, user as user_repo,
};
use pgb_panel::models::{AdminDetails, AdminModify};
use pgb_telegram::{ParseMode, TextMessage};
use serde_json::{Value, json};

use super::logging::{ActorRole, EVENT_IMPORT, ResellerLog, send_reseller_log};
use super::plan_validation::PREPAID_MODES;
use super::pricing::pricing_mode_label;
use crate::billing::reseller_purchase::{generate_admin_password, panel_login_url};
use crate::panels::Panel;
use crate::panels::admins::{find_admin_by_username, modify_reseller_admin};
use crate::{Ctx, LogText};

pub struct ImportOutcome {
    pub ok: bool,
    pub message: String,
}

impl ImportOutcome {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
        }
    }
}

fn extract_admin_max_users(admin: &AdminDetails) -> Option<i64> {
    admin
        .permission_overrides
        .as_ref()
        .and_then(|overrides| overrides.max_users)
        .filter(|value| *value > 0)
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn format_admin_expire(admin: &AdminDetails) -> Option<String> {
    let expire = admin.extra.get("expire")?;
    match expire {
        Value::Null => None,
        Value::Number(number) if number.as_f64().is_some_and(|v| v > 0.0) => {
            let stamp = number.as_f64().unwrap_or(0.0).trunc();
            timestamp_to_persian_expiry(DateInput::Timestamp(stamp)).ok()
        }
        other => {
            let text = value_text(other).trim().to_string();
            (!text.is_empty()).then_some(text)
        }
    }
}

pub fn format_panel_admin_preview(admin: &AdminDetails, panel_name: &str) -> String {
    let username = match admin.username.trim() {
        "" => "—".to_string(),
        name => name.to_string(),
    };
    let used = admin.used_traffic.unwrap_or(0);
    let data_limit = admin.data_limit.unwrap_or(0);
    let total_users = admin.total_users.unwrap_or(0);
    let status = admin.status.map_or("—", |status| status.as_str());
    let note = match admin.note.as_deref().unwrap_or("").trim() {
        "" => "—",
        note => note,
    };
    let max_users = extract_admin_max_users(admin);
    let expire_text = format_admin_expire(admin);
    let role_name = admin
        .role
        .as_ref()
        .and_then(|role| role.name.clone())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty());

    let mut lines = vec![
        fa_with("reseller_import.title", &[("panel", &panel_name)]),
        String::new(),
        fa_with("reseller_import.username", &[("username", &username)]),
        fa_with("reseller_import.status", &[("status", &status)]),
    ];
    if let Some(role) = role_name {
        lines.push(fa_with("admin_reseller_plans.line_role", &[("role", &role)]));
    }
    let used = format_size(Some(PyNum::Int(used)), 0);
    lines.push(if data_limit != 0 {
        let limit = format_size(Some(PyNum::Int(data_limit)), 0);
        fa_with("reseller_import.traffic", &[("used", &used), ("limit", &limit)])
    } else {
        fa_with("reseller_import.traffic_unlimited", &[("used", &used)])
    });
    lines.push(match max_users {
        Some(max) => fa_with(
            "reseller_import.users_limited",
            &[("count", &total_users), ("max", &max)],
        ),
        None => fa_with("reseller_import.users", &[("count", &total_users)]),
    });
    if let Some(expiry) = expire_text {
        lines.push(fa_with("reseller.detail_expiry", &[("date", &expiry)]));
    }
    lines.push(fa_with("reseller_import.note", &[("note", &note)]));
    lines.push(String::new());
    lines.push(fa("reseller_import.ask_telegram_id").to_string());
    lines.push(fa("reseller_import.start_needed").to_string());
    lines.join("\n")
}

pub async fn import_existing_reseller_admin(
    ctx: &Ctx,
    panel_code: i64,
    username: &str,
    telegram_id: i64,
    plan_id: i64,
    actor_id: Option<i64>,
) -> anyhow::Result<ImportOutcome> {
    let db = &ctx.app.db;
    let username = username.trim();
    if username.is_empty() {
        return Ok(ImportOutcome::failed(fa("reseller_import.bad_username")));
    }
    let panel_row = panels_repo::get_panel_by_code(db, panel_code)
        .await?
        .filter(|panel| panel.kind().supports_resellers());
    let Some(panel_row) = panel_row else {
        return Ok(ImportOutcome::failed(fa("manage_user.panel_not_found")));
    };
    let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
        return Ok(ImportOutcome::failed(fa("reseller.plan_not_found")));
    };
    if plan.panel_code != panel_code {
        return Ok(ImportOutcome::failed(fa("reseller_import.plan_other_panel")));
    }
    if user_repo::read_user(db, telegram_id).await?.is_none() {
        return Ok(ImportOutcome::failed(fa_with(
            "reseller_import.user_not_started",
            &[("user_id", &telegram_id)],
        )));
    }
    if reseller_accounts::get_by_panel_username(db, panel_code, username)
        .await
        .is_some()
    {
        return Ok(ImportOutcome::failed(fa("reseller_import.already_added")));
    }

    let mut panel = Panel::new(panel_row.clone());
    let admin = match find_admin_by_username(ctx, &mut panel, username).await {
        Ok(Some(admin)) => admin,
        Ok(None) => {
            return Ok(ImportOutcome::failed(fa("admin_reseller_plans.admin_not_found")));
        }
        Err(err) => {
            tracing::error!("get_reseller_admin failed panel={panel_code} username={username}: {err}");
            return Ok(ImportOutcome::failed(fa("reseller_import.fetch_failed")));
        }
    };

    let password = generate_admin_password(16, Some(username));
    let modify = AdminModify {
        password: Some(password.clone()),
        note: Some(telegram_id.to_string()),
        ..AdminModify::default()
    };
    if let Err(err) = modify_reseller_admin(ctx, &mut panel, admin.id, modify).await {
        tracing::error!("modify_reseller_admin failed username={username}: {err}");
        return Ok(ImportOutcome::failed(fa("reseller_import.panel_update_failed")));
    }

    let data_limit = admin.data_limit.filter(|value| *value != 0);
    let max_users = extract_admin_max_users(&admin);
    let expiration = (PREPAID_MODES.contains(&plan.pricing_mode.as_str()) && plan.duration > 0)
        .then(|| day_to_timestamp(plan.duration));
    let now = time_date(None)?.stamp;
    let billing_state = json!({
        "started_at": now,
        "last_billed_at": now,
        "setup_fee": 0,
        "total_billed": 0,
    });
    let key = secrets::get_crypto_key()?;
    let created = reseller_accounts::create_account(
        db,
        vec![
            ("code", reseller_accounts::generate_unique_code().into()),
            ("telegram_id", telegram_id.into()),
            ("panel_code", panel_code.into()),
            ("panel_admin_id", admin.id.into()),
            ("username", username.into()),
            ("password_encrypted", encrypt_data(&password, &key).into()),
            ("plan_id", plan.id.into()),
            ("pricing_mode", plan.pricing_mode.clone().into()),
            ("data_limit", data_limit.into()),
            ("max_users", max_users.into()),
            ("purchased_volume", None::<f64>.into()),
            ("createtime", now.into()),
            ("expiration_time", expiration.into()),
            ("status", "active".into()),
            ("billing_state", json_dumps_unicode(&billing_state).into()),
            ("billed_traffic", admin.used_traffic.unwrap_or(0).into()),
        ],
    )
    .await;
    let account = match created {
        Ok(account) => account,
        Err(err) => {
            tracing::error!("create_account after import failed: {err}");
            return Ok(ImportOutcome::failed(fa("reseller_import.save_failed")));
        }
    };

    send_reseller_log(
        ctx,
        ResellerLog {
            title: "admin_logs.reseller_import",
            account: Some(&account),
            actor_id,
            actor_role: Some(ActorRole::Admin),
            extra_lines: vec![
                LogText::t("admin_logs.reseller_import_source", &[]),
                LogText::t("admin_logs.reseller_import_wallet", &[]),
            ],
            event: Some(EVENT_IMPORT),
            ..ResellerLog::default()
        },
    )
    .await?;

    let notified = notify_imported_reseller_user(ctx, &account, &password, Some(&panel_row)).await;
    let key = if notified {
        "reseller_import.done_notified"
    } else {
        "reseller_import.done_not_notified"
    };
    let message = fa_with(
        key,
        &[
            ("username", &username),
            ("code", &account.code),
            ("password", &password),
        ],
    );
    Ok(ImportOutcome { ok: true, message })
}

pub async fn notify_imported_reseller_user(
    ctx: &Ctx,
    account: &ResellerAccount,
    password: &str,
    panel: Option<&Panels>,
) -> bool {
    let loaded;
    let panel = match panel {
        Some(panel) => Some(panel),
        None => {
            loaded = panels_repo::get_panel_by_code(&ctx.app.db, account.panel_code)
                .await
                .ok()
                .flatten();
            loaded.as_ref()
        }
    };
    let panel_url = panel.map_or_else(
        || "—".to_string(),
        |panel| panel_login_url(&Panel::new(panel.clone())),
    );
    let panel_name = panel.map_or_else(|| account.panel_code.to_string(), |p| p.name.clone());
    let mode = pricing_mode_label(&account.pricing_mode);
    let text = fa_with(
        "reseller_import.activated",
        &[
            ("code", &account.code),
            ("url", &panel_url),
            ("username", &account.username),
            ("password", &password),
            ("mode", &mode),
            ("panel", &panel_name),
        ],
    );
    let message = TextMessage::new(text, ParseMode::CustomMarkdown);
    match ctx.tg.send_message(account.telegram_id, &message).await {
        Ok(_) => true,
        Err(err) => {
            tracing::error!(
                "notify imported reseller failed telegram_id={} code={}: {err}",
                account.telegram_id,
                account.code
            );
            false
        }
    }
}
