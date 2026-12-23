use pgb_core::i18n::{is_text, tr};
use pgb_domain::db::SqlValue;
use pgb_domain::repo::cards;
use pgb_domain::repo::manual_auto_approve_rules as maar;
use serde_json::Value;

use super::keyboards;
use super::service::{active_card, maar_menu, random_mode_status, require_settings, update};
use super::states::SETTINGS_CARD_TO_CARD_STEP;
use super::texts;
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::keyboards::admin::btn_cardtocard_settings;
use crate::plugins::PluginContext;
use crate::plugins::admin::plans::service::send_to;
use crate::shared::utils::pytext::{digits_to_i64, py_isdigit, state_value_text};
use crate::state;

async fn delete_message(event: &MessageEvent, offset: i32) {
    let target = event.id() + offset;
    let _ = event
        .ctx()
        .tg
        .delete_messages(event.chat_id(), &[target], true)
        .await;
}

async fn delete_both(event: &MessageEvent) {
    delete_message(event, -1).await;
    delete_message(event, 0).await;
}

fn digits(msg: &str) -> Option<i64> {
    if py_isdigit(msg) { digits_to_i64(msg) } else { None }
}

fn int_value(value: &Value) -> anyhow::Result<i64> {
    super::super::settings::states::as_int(value)
        .ok_or_else(|| anyhow::anyhow!("int() argument must be a string or a number: {value}"))
}

async fn show_gateway_settings(event: &MessageEvent) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
    let settings = require_settings(ctx).await?;
    let active = active_card(ctx).await?;
    send_to(
        ctx,
        user_id,
        texts::gateway_settings_message(
            &texts::manual_card_info(active.as_ref()),
            &random_mode_status(&settings),
            &settings,
        ),
    )
    .buttons(btn_cardtocard_settings(Some(&settings)))
    .await?;
    Ok(())
}

async fn save_limits(event: &MessageEvent, min_key: &str, max_key: &str, max: i64) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let min_val = int_value(&state::get_data(ctx, user_id, min_key).await)?;
    let settings = require_settings(ctx).await?;
    update(
        ctx,
        &settings,
        &[(min_key, Value::from(min_val)), (max_key, Value::from(max))],
    )
    .await;
    state::clear_user(ctx, user_id).await;
    Ok(())
}

async fn set_bonus_percent(event: &MessageEvent, msg: &str, key: &str, saved_key: &str) -> HandlerResult {
    let ctx = event.ctx();
    let Some(percent) = digits(msg) else {
        delete_both(event).await;
        event
            .respond(tr("admin_payment.numeric_only", &[]))
            .buttons(keyboards::back_to_bonus_menu_button())
            .await?;
        return Ok(());
    };
    if !(0..=100).contains(&percent) {
        delete_both(event).await;
        event
            .respond(tr("admin_payment.percent_out_of_range", &[]))
            .buttons(keyboards::back_to_bonus_menu_button())
            .await?;
        return stop_propagation();
    }
    let settings = require_settings(ctx).await?;
    update(ctx, &settings, &[(key, Value::from(percent))]).await;
    state::set_step(ctx, event.sender_id(), SETTINGS_CARD_TO_CARD_STEP).await;
    let settings = require_settings(ctx).await?;
    let (bonus_text, buttons) = keyboards::get_bonus_settings_menu(&settings);
    delete_both(event).await;
    event
        .respond(tr(
            saved_key,
            &[("percent", &percent), ("bonus_text", &bonus_text)],
        ))
        .buttons(buttons)
        .await?;
    Ok(())
}

fn is_none_word(msg: &str, allow_empty: bool) -> bool {
    let lower = msg.to_lowercase();
    lower == "none" || lower == "-" || (allow_empty && lower.is_empty())
}

async fn message_handler_settings_payment(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let msg = event.text().to_string();
    let msg = msg.as_str();
    let has_msg = !msg.is_empty();

    if is_text("admin_menu.payment_settings", msg) {
        show_gateway_settings(&event).await?;
        return Ok(());
    }
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();
    let numeric = digits(msg);

    match step.as_str() {
        "chng_auto_card_number" | "chng_auto_card_name" if has_msg => {
            delete_both(&event).await;
            let settings = require_settings(ctx).await?;
            let (key, text) = if step == "chng_auto_card_number" {
                (
                    "cart_num",
                    tr("admin_payment.auto_card_number_saved", &[("card_number", &msg)]),
                )
            } else {
                (
                    "cart_name",
                    tr("admin_payment.auto_card_name_saved", &[("card_name", &msg)]),
                )
            };
            update(ctx, &settings, &[(key, Value::from(msg))]).await;
            event
                .respond(text)
                .buttons(keyboards::back_to_auto_card_row())
                .await?;
            state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
        }
        "add_card_number" if has_msg => {
            state::set_data(ctx, user_id, "new_card_number", msg).await;
            state::set_step(ctx, user_id, "add_card_name").await;
            event.respond(tr("admin_payment.card_name_prompt", &[])).await?;
        }
        "add_card_name" if has_msg => {
            let number =
                state_value_text(&state::get_data(ctx, user_id, "new_card_number").await).unwrap_or_default();
            cards::add_card(&ctx.app.db, &number, msg, true).await;
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
            event.respond(tr("admin_payment.card_added", &[])).await?;
        }
        "set_manual_min" | "set_auto_min" | "set_crypto_min" => {
            let Some(value) = numeric else {
                event.respond(tr("admin_payment.numeric_only", &[])).await?;
                return Ok(());
            };
            let (data_key, next_step) = match step.as_str() {
                "set_manual_min" => ("manual_deposit_min", "set_manual_max"),
                "set_auto_min" => ("auto_deposit_min", "set_auto_max"),
                _ => ("crypto_deposit_min", "set_crypto_max"),
            };
            state::set_data(ctx, user_id, data_key, value).await;
            state::set_step(ctx, user_id, next_step).await;
            match step.as_str() {
                "set_manual_min" => {
                    event.respond(tr("admin_payment.manual_max_prompt", &[])).await?;
                }
                "set_auto_min" => {
                    event.respond(tr("admin_payment.auto_max_prompt", &[])).await?;
                }
                _ => {
                    event
                        .respond(tr("admin_payment.crypto_min_prompt", &[]))
                        .buttons(keyboards::crypto_limit_back_button())
                        .await?;
                }
            }
        }
        "set_manual_max" | "set_auto_max" | "set_crypto_max" => {
            let Some(value) = numeric else {
                event.respond(tr("admin_payment.numeric_only", &[])).await?;
                return Ok(());
            };
            match step.as_str() {
                "set_manual_max" => {
                    save_limits(&event, "manual_deposit_min", "manual_deposit_max", value).await?;
                    state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
                    event
                        .respond(tr("admin_payment.manual_limits_saved", &[]))
                        .buttons(keyboards::back_to_settings_card_row())
                        .await?;
                }
                "set_auto_max" => {
                    save_limits(&event, "auto_deposit_min", "auto_deposit_max", value).await?;
                    state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
                    event
                        .respond(tr("admin_payment.auto_limits_saved", &[]))
                        .buttons(keyboards::back_to_auto_card_row())
                        .await?;
                }
                _ => {
                    save_limits(&event, "crypto_deposit_min", "crypto_deposit_max", value).await?;
                    state::set_step(ctx, user_id, "panel").await;
                    let settings = require_settings(ctx).await?;
                    event
                        .respond(tr("admin_payment.crypto_limits_saved", &[]))
                        .buttons(btn_cardtocard_settings(Some(&settings)))
                        .await?;
                }
            }
        }
        "set_reseller_min_wallet" => {
            let Some(value) = numeric else {
                event.respond(tr("admin_payment.numeric_only", &[])).await?;
                return Ok(());
            };
            let settings = require_settings(ctx).await?;
            update(
                ctx,
                &settings,
                &[("reseller_min_wallet_balance", Value::from(value))],
            )
            .await;
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
            event
                .respond(tr("admin_payment.reseller_min_wallet_saved", &[]))
                .buttons(keyboards::back_to_settings_card_row())
                .await?;
        }
        "set_manual_bonus_percent" => {
            return set_bonus_percent(
                &event,
                msg,
                "manual_bonus_percent",
                "admin_payment.manual_bonus_saved",
            )
            .await;
        }
        "set_auto_bonus_percent" => {
            return set_bonus_percent(
                &event,
                msg,
                "auto_bonus_percent",
                "admin_payment.auto_bonus_saved",
            )
            .await;
        }
        "set_stars_bonus_percent" => {
            return set_bonus_percent(
                &event,
                msg,
                "stars_bonus_percent",
                "admin_payment.stars_bonus_saved",
            )
            .await;
        }
        "set_crypto_bonus_percent" => {
            return set_bonus_percent(
                &event,
                msg,
                "crypto_bonus_percent",
                "admin_payment.crypto_bonus_saved",
            )
            .await;
        }
        "maar_add_min" if numeric.is_some() => {
            state::set_data(ctx, user_id, "maar_min", numeric.unwrap_or_default()).await;
            state::set_step(ctx, user_id, "maar_add_max").await;
            event.respond(tr("admin_payment.rule_max_prompt", &[])).await?;
        }
        "maar_add_max" => {
            let max_val = if is_none_word(msg, true) { None } else { numeric };
            if max_val.is_none() && !is_none_word(msg, true) {
                event
                    .respond(tr("admin_payment.rule_number_or_none", &[]))
                    .await?;
                return Ok(());
            }
            state::set_data(ctx, user_id, "maar_max", max_val).await;
            state::set_step(ctx, user_id, "maar_add_delay").await;
            event.respond(tr("admin_payment.rule_delay_prompt", &[])).await?;
        }
        "maar_add_delay" if numeric.is_some() => {
            let max_raw = state::get_data(ctx, user_id, "maar_max").await;
            let max = match &max_raw {
                Value::Null => None,
                Value::String(text) if text.is_empty() => None,
                other => Some(int_value(other)?),
            };
            let min = int_value(&state::get_data(ctx, user_id, "maar_min").await)?;
            maar::create(&ctx.app.db, min, max, numeric.unwrap_or_default(), true, None).await?;
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
            let (text, buttons) = maar_menu(ctx).await?;
            event.respond(text).buttons(buttons).await?;
        }
        "maar_edit_min" | "maar_edit_max" | "maar_edit_delay" => {
            let rule_id = int_value(&state::get_data(ctx, user_id, "maar_rule_id").await)?;
            let (field, value) = match step.as_str() {
                "maar_edit_max" => {
                    let value = if is_none_word(msg, false) { None } else { numeric };
                    if value.is_none() && !is_none_word(msg, false) {
                        event
                            .respond(tr("admin_payment.rule_number_or_none", &[]))
                            .await?;
                        return Ok(());
                    }
                    ("max_successful_tx", value)
                }
                other => {
                    let Some(value) = numeric else {
                        event.respond(tr("admin_payment.rule_numbers_only", &[])).await?;
                        return Ok(());
                    };
                    let field = if other == "maar_edit_min" {
                        "min_successful_tx"
                    } else {
                        "auto_approve_delay_minutes"
                    };
                    (field, Some(value))
                }
            };
            maar::update(&ctx.app.db, rule_id, vec![(field, SqlValue::from(value))]).await?;
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
            event
                .respond(tr("admin_payment.rule_saved", &[]))
                .buttons(keyboards::maar_saved_back_button(rule_id))
                .await?;
        }
        _ => {}
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new().incoming().from_users(admins),
        message_handler_settings_payment,
    )?;
    Ok(())
}
