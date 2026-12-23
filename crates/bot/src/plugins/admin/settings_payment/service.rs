use pgb_core::i18n::tr;
use std::sync::Arc;

use pgb_domain::models::{ManualCard, Settings};
use pgb_domain::repo::manual_auto_approve_rules as maar;
use pgb_domain::repo::secrets::get_sms_webhook_secret;
use pgb_domain::repo::{cards, settings as settings_repo};
use pgb_services::Ctx;
use pgb_services::payments::gateway_admin::sms_webhook_url;
use serde_json::Value;

use super::keyboards;
use super::texts::{self, maar_delay, maar_menu_header, maar_range, mask_secret};
use crate::framework::{CallbackEvent, EventCommon};
use crate::keyboards::markup::InlineRows;

pub async fn require_settings(ctx: &Ctx) -> anyhow::Result<Arc<Settings>> {
    settings_repo::get_settings(&ctx.app.db)
        .await
        .ok_or_else(|| anyhow::anyhow!("settings row is missing"))
}

pub async fn update(ctx: &Ctx, settings: &Settings, updates: &[(&str, Value)]) {
    settings_repo::update_setting(&ctx.app.db, settings.id, updates).await;
}

pub fn webhook_url(ctx: &Ctx) -> Option<String> {
    sms_webhook_url(&ctx.app.config.webapp_url)
}

pub async fn active_card(ctx: &Ctx) -> anyhow::Result<Option<ManualCard>> {
    Ok(cards::get_all_cards(&ctx.app.db)
        .await?
        .into_iter()
        .find(|card| card.active == Some(true)))
}

pub async fn maar_menu(ctx: &Ctx) -> anyhow::Result<(String, InlineRows)> {
    let db = &ctx.app.db;
    let settings = settings_repo::get_settings(db).await;
    let master = if settings.is_some_and(|s| s.flag("manual_auto_confirm")) {
        "✅"
    } else {
        "❌"
    };
    let rules = maar::get_all(db, false).await?;
    let mut text = maar_menu_header(master);
    for (index, rule) in rules.iter().enumerate() {
        let status = if rule.is_active { "✅" } else { "❌" };
        text.push_str(&format!(
            "\n{}. {status} `{}` → {}",
            index + 1,
            maar_range(rule),
            maar_delay(rule)
        ));
    }
    if rules.is_empty() {
        text.push_str(&tr("admin_payment.rules_empty", &[]));
    }
    Ok((text, keyboards::maar_menu_buttons(&rules)))
}

pub async fn maar_show_rule(event: &CallbackEvent, rule_id: i64) -> anyhow::Result<()> {
    let db = &event.ctx().app.db;
    let Some(rule) = maar::get(db, rule_id).await? else {
        event
            .answer_alert(tr("admin_payment.rule_not_found", &[]))
            .await?;
        return Ok(());
    };
    let rules = maar::get_all(db, false).await?;
    event
        .edit(texts::maar_rule_detail(rule_id, &rule))
        .buttons(keyboards::maar_show_rule_buttons(rule_id, &rules)?)
        .await?;
    Ok(())
}

pub async fn show_sms_webhook_menu(
    event: &CallbackEvent,
    show_key: bool,
    note: Option<&str>,
) -> anyhow::Result<()> {
    let key = get_sms_webhook_secret();
    let display = if show_key {
        key.clone()
    } else {
        mask_secret(Some(&key))
    };
    event
        .edit(texts::sms_webhook_message(
            webhook_url(event.ctx()).as_deref(),
            &display,
            note,
        ))
        .buttons(keyboards::sms_webhook_buttons(show_key && !key.is_empty()))
        .await?;
    Ok(())
}

pub async fn show_auto_card_menu(event: &CallbackEvent) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let settings = require_settings(ctx).await?;
    event
        .edit(texts::auto_card_menu_message(
            &settings,
            webhook_url(ctx).as_deref(),
        ))
        .buttons(keyboards::auto_card_menu_buttons(&settings))
        .await?;
    Ok(())
}

pub fn random_mode_status(settings: &Settings) -> String {
    if settings.flag("manual_card_random_mode") {
        tr("admin_payment.random_mode_active", &[])
    } else {
        tr("admin_payment.random_mode_inactive", &[])
    }
}
