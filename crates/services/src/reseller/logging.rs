use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, Placeholder, fa};
use pgb_domain::format::dates::{DateInput, timestamp_to_persian_expiry};
use pgb_domain::format::traffic::format_size_in;
use pgb_domain::models::ResellerAccount;
use pgb_domain::pyfmt::fmt_g;
use pgb_domain::repo::{panels as panels_repo, reseller_events, reseller_plans};
use serde_json::{Map, Value};

use super::runway::format_runway_in;
use crate::{Ctx, LogText};

pub const EVENT_PURCHASE: &str = "purchase";
pub const EVENT_IMPORT: &str = "import";
pub const EVENT_RENEW: &str = "renew";
pub const EVENT_CAPACITY: &str = "capacity";
pub const EVENT_PAUSE: &str = "pause";
pub const EVENT_RESUME: &str = "resume";
pub const EVENT_ADMIN_PAUSE: &str = "admin_pause";
pub const EVENT_ADMIN_RESUME: &str = "admin_resume";
pub const EVENT_SUSPEND: &str = "suspend";
pub const EVENT_REACTIVATE: &str = "reactivate";
pub const EVENT_USAGE_CAP_SET: &str = "usage_cap_set";
pub const EVENT_USAGE_CAP_HIT: &str = "usage_cap_hit";
pub const EVENT_PASSWORD: &str = "password";
pub const EVENT_LOW_BALANCE: &str = "low_balance";
pub const EVENT_EXPIRY_REMINDER: &str = "expiry_reminder";
pub const EVENT_EXPIRE: &str = "expire";
pub const EVENT_PURGE: &str = "purge";
pub const EVENT_DELETE: &str = "delete";
pub const EVENT_EXTEND: &str = "extend";
pub const EVENT_MAX_USERS: &str = "max_users";
pub const EVENT_PRICE_CHANGE: &str = "price_change";
pub const EVENT_EXTRA_DAYS: &str = "extra_days";
pub const EVENT_EXTRA_VOLUME: &str = "extra_volume";
pub const EVENT_DATA_LIMIT: &str = "data_limit";
pub const EVENT_PLAN_CHANGE: &str = "plan_change";
pub const EVENT_PANEL_SYNC: &str = "panel_sync";
pub const EVENT_USAGE_FORGIVEN: &str = "usage_forgiven";

const LOG_TYPE_RESELLER: &str = "reseller";
const PANEL_EVENT_TYPE: &str = "panel";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorRole {
    Admin,
    User,
}

impl ActorRole {
    fn key(self) -> &'static str {
        match self {
            Self::Admin => "admin_logs.reseller_role_admin",
            Self::User => "admin_logs.reseller_role_user",
        }
    }

    pub fn stored(self) -> &'static str {
        fa(self.key())
    }
}

// The event history keeps the Persian title; `title` is its catalog key.
#[derive(Default)]
pub struct ResellerLog<'a> {
    pub title: &'a str,
    pub title_values: &'a [Placeholder<'a>],
    pub account: Option<&'a ResellerAccount>,
    pub actor_id: Option<i64>,
    pub actor_role: Option<ActorRole>,
    pub extra_lines: Vec<LogText>,
    pub event: Option<&'a str>,
    pub data: Option<Map<String, Value>>,
    pub telegram_id: Option<i64>,
}

fn in_language(key: &str, lang: &str, placeholders: &[Placeholder<'_>]) -> String {
    I18n::global().t(key, Some(lang), placeholders)
}

fn both_languages(render: impl Fn(&str) -> String) -> LogText {
    LogText::new(render(DEFAULT_LANGUAGE), render("en"))
}

pub(super) fn size_line(key: &str, bytes: i64) -> LogText {
    both_languages(|lang| {
        in_language(
            key,
            lang,
            &[("size", &format_size_in(Some(bytes.into()), 0, lang))],
        )
    })
}

pub(super) fn limit_line(key: &str, bytes: i64) -> LogText {
    both_languages(|lang| {
        let limit = if bytes != 0 {
            format_size_in(Some(bytes.into()), 0, lang)
        } else {
            in_language("format.unlimited", lang, &[])
        };
        in_language(key, lang, &[("limit", &limit)])
    })
}

pub(super) fn new_cap_line(cap_bytes: Option<i64>) -> LogText {
    match cap_bytes {
        Some(cap) => size_line("admin_logs.reseller_new_cap", cap),
        None => LogText::t("admin_logs.reseller_new_cap_none", &[]),
    }
}

pub(super) fn reason_line(reason: impl Fn(&str) -> String) -> LogText {
    both_languages(|lang| in_language("admin_logs.reseller_reason", lang, &[("reason", &reason(lang))]))
}

pub(super) fn runway_line(hours_left: Option<f64>) -> LogText {
    both_languages(|lang| {
        in_language(
            "admin_logs.reseller_runway",
            lang,
            &[("runway", &format_runway_in(hours_left, lang))],
        )
    })
}

fn mode_line(mode: &str) -> LogText {
    let key = match mode {
        "fixed" => "admin_logs.reseller_mode_fixed",
        "unlimited" => "admin_logs.reseller_mode_unlimited",
        "per_gb" => "admin_logs.reseller_mode_per_gb",
        "per_tb" => "admin_logs.reseller_mode_per_tb",
        "hourly" => "admin_logs.reseller_mode_hourly",
        "usage" => "admin_logs.reseller_mode_usage",
        other => return LogText::t("admin_logs.reseller_mode", &[("mode", &other)]),
    };
    both_languages(|lang| {
        in_language(
            "admin_logs.reseller_mode",
            lang,
            &[("mode", &in_language(key, lang, &[]))],
        )
    })
}

fn actor_line(actor_id: i64, role: ActorRole) -> LogText {
    both_languages(|lang| {
        in_language(
            "admin_logs.reseller_actor",
            lang,
            &[
                ("actor_id", &actor_id),
                ("role", &in_language(role.key(), lang, &[])),
            ],
        )
    })
}

fn join_lines(lines: &[LogText]) -> LogText {
    let mut text = LogText::default();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            text.push("\n", "\n");
        }
        text.append(line);
    }
    text
}

async fn account_context_lines(ctx: &Ctx, account: &ResellerAccount) -> anyhow::Result<Vec<LogText>> {
    let db = &ctx.app.db;
    let panel = panels_repo::get_panel_by_code(db, account.panel_code).await?;
    let panel_name = panel.as_ref().map_or("—", |panel| panel.name.as_str());
    let plan = match account.plan_id.filter(|id| *id != 0) {
        Some(plan_id) => reseller_plans::get_plan(db, plan_id).await,
        None => None,
    };

    let mut lines = vec![
        LogText::t("admin_logs.reseller_user", &[("user_id", &account.telegram_id)]),
        LogText::t("admin_logs.reseller_code", &[("code", &account.code)]),
        LogText::t("admin_logs.reseller_username", &[("username", &account.username)]),
        LogText::t(
            "admin_logs.reseller_panel",
            &[("panel", &panel_name), ("code", &account.panel_code)],
        ),
        mode_line(&account.pricing_mode),
        LogText::t("admin_logs.reseller_status", &[("status", &account.status)]),
    ];
    if let Some(plan) = plan {
        lines.push(LogText::t("admin_logs.reseller_plan", &[("plan_id", &plan.id)]));
    }
    if let Some(volume) = account.purchased_volume.filter(|v| *v != 0.0) {
        lines.push(LogText::t(
            "admin_logs.reseller_bought_volume",
            &[("volume", &fmt_g(volume))],
        ));
    }
    if let Some(limit) = account.data_limit.filter(|v| *v != 0) {
        lines.push(size_line("admin_logs.reseller_traffic_limit", limit));
    }
    if let Some(max_users) = account.max_users.filter(|v| *v != 0) {
        lines.push(LogText::t(
            "admin_logs.reseller_user_limit",
            &[("count", &max_users)],
        ));
    }
    if let Some(expiration) = account.expiration_time.filter(|v| *v != 0) {
        let expiry = timestamp_to_persian_expiry(DateInput::Timestamp(expiration as f64))?;
        lines.push(LogText::t("admin_logs.reseller_expiry", &[("date", &expiry)]));
    }
    Ok(lines)
}

pub async fn send_reseller_log(ctx: &Ctx, log: ResellerLog<'_>) -> anyhow::Result<()> {
    if let Some(event) = log.event {
        let account_code = log.account.map(|account| account.code);
        let telegram_id = log.account.map(|account| account.telegram_id).or(log.telegram_id);
        reseller_events::add_event(
            &ctx.app.db,
            event,
            &in_language(log.title, DEFAULT_LANGUAGE, log.title_values),
            account_code,
            telegram_id,
            log.actor_id,
            log.actor_role.map(ActorRole::stored),
            log.data.as_ref(),
            PANEL_EVENT_TYPE,
        )
        .await;
    }

    let mut text = LogText::new("<b>", "<b>");
    text.append(&LogText::t(log.title, log.title_values));
    text.push("</b>", "</b>");
    let mut sections = Vec::new();
    if let Some(actor_id) = log.actor_id {
        sections.push(vec![actor_line(
            actor_id,
            log.actor_role.unwrap_or(ActorRole::User),
        )]);
    }
    if let Some(account) = log.account {
        sections.push(account_context_lines(ctx, account).await?);
    }
    if !log.extra_lines.is_empty() {
        sections.push(log.extra_lines);
    }
    for section in &sections {
        text.push("\n\n", "\n\n");
        text.append(&join_lines(section));
    }
    ctx.enqueue_log_text(LOG_TYPE_RESELLER, text).await;
    Ok(())
}
