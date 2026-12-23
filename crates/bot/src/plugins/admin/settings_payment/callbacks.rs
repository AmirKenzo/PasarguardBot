use pgb_core::i18n::{fa_with, tr};
use pgb_domain::db::{self as dbx, SqlValue};
use pgb_domain::models::Transaction;
use pgb_domain::models::consts::secrets::SECRET_SMS_WEBHOOK;
use pgb_domain::models::enums::TransactionStatus;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::manual_auto_approve_rules::{self as maar, is_webapp_receipt_log};
use pgb_domain::repo::secrets::get_sms_webhook_secret;
use pgb_domain::repo::{cards, secrets, transactions, user as user_repo};
use pgb_services::billing::direct_pay::{self, bot_text};
use pgb_services::payments::manual_card::{format_named, message_text};
use pgb_services::payments::manual_card_log::{ManualCardCaption, build_manual_card_log_caption};
use pgb_services::{Ctx, LogText};
use serde_json::Value;

use super::keyboards;
use super::service::{
    active_card, maar_menu, maar_show_rule, random_mode_status, require_settings, show_auto_card_menu,
    show_sms_webhook_menu, update, webhook_url,
};
use super::states::{REVIEW_PREFIXES, SETTINGS_CARD_TO_CARD_STEP, is_settings_payment_callback};
use super::texts::{self, CARD_VISIBILITY_ALL, CARD_VISIBILITY_SAFE_MODE, sint, sval};
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::keyboards::admin::btn_cardtocard_settings;
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::plugins::admin::plans::service::send_to;
use crate::shared::utils::pytext::py_int_text;
use crate::state;

fn id_part(data: &str) -> anyhow::Result<i64> {
    let raw = data.split(':').nth(1).unwrap_or_default();
    py_int_text(raw).ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {raw:?}"))
}

async fn edit_bonus_menu(event: &CallbackEvent) -> anyhow::Result<()> {
    let settings = require_settings(event.ctx()).await?;
    let (text, buttons) = keyboards::get_bonus_settings_menu(&settings);
    event.edit(text).buttons(buttons).await?;
    Ok(())
}

async fn toggle_flag(event: &CallbackEvent, key: &str) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let settings = require_settings(ctx).await?;
    update(ctx, &settings, &[(key, Value::Bool(!settings.flag(key)))]).await;
    Ok(())
}

async fn show_gateway_settings(event: &CallbackEvent) -> anyhow::Result<()> {
    let ctx = event.ctx();
    let settings = require_settings(ctx).await?;
    let active = active_card(ctx).await?;
    event
        .edit(texts::gateway_settings_back_message(
            active.as_ref(),
            &random_mode_status(&settings),
            &settings,
        ))
        .buttons(btn_cardtocard_settings(Some(&settings)))
        .await?;
    Ok(())
}

async fn set_step_and_edit(
    event: &CallbackEvent,
    step: &str,
    text: impl Into<String>,
    buttons: InlineRows,
) -> anyhow::Result<()> {
    state::set_step(event.ctx(), event.sender_id(), step).await;
    event.edit(text).buttons(buttons).await?;
    Ok(())
}

async fn callback_settings_payment(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let data = event.data_str();
    let data = data.as_str();

    match data {
        "add_manual_card" => {
            set_step_and_edit(
                &event,
                "add_card_number",
                tr("admin_payment.card_number_prompt", &[]),
                keyboards::back_to_settings_card_row(),
            )
            .await?;
        }
        "select_active_card" | "delete_manual_card" => {
            let all = cards::get_all_cards(db).await?;
            if all.is_empty() {
                event
                    .edit(tr("admin_payment.no_cards", &[]))
                    .buttons(keyboards::back_to_settings_card_row())
                    .await?;
            } else if data == "select_active_card" {
                event
                    .edit(tr("admin_payment.select_active_card", &[]))
                    .buttons(keyboards::card_list_buttons(&all, "set_active_card", true))
                    .await?;
            } else {
                event
                    .edit(tr("admin_payment.delete_card_prompt", &[]))
                    .buttons(keyboards::card_list_buttons(&all, "remove_card", false))
                    .await?;
            }
        }
        _ if data.starts_with("set_active_card:") => {
            cards::set_active(db, id_part(data)?).await?;
            event
                .edit(tr("admin_payment.active_card_updated", &[]))
                .buttons(keyboards::back_to_settings_card_row())
                .await?;
        }
        _ if data.starts_with("remove_card:") => {
            cards::delete_card(db, id_part(data)?).await?;
            event
                .edit(tr("admin_payment.card_deleted", &[]))
                .buttons(keyboards::back_to_settings_card_row())
                .await?;
        }
        _ if data.starts_with("chng_auto_card_number") => {
            event
                .edit(tr("admin_payment.auto_card_number_prompt", &[]))
                .buttons(keyboards::back_to_auto_card_row())
                .await?;
            state::set_step(ctx, user_id, "chng_auto_card_number").await;
        }
        _ if data.starts_with("chng_auto_card_name") => {
            event
                .edit(tr("admin_payment.auto_card_name_prompt", &[]))
                .buttons(keyboards::back_to_auto_card_row())
                .await?;
            state::set_step(ctx, user_id, "chng_auto_card_name").await;
        }
        "toggle_manual_auto_confirm" | "toggle_manual_card_random_mode" => {
            let key = data.strip_prefix("toggle_").unwrap_or(data);
            toggle_flag(&event, key).await?;
            show_gateway_settings(&event).await?;
        }
        "toggle_manual_card_visibility" => {
            let settings = require_settings(ctx).await?;
            let mode = if texts::manual_card_safe_mode_only(Some(&settings)) {
                CARD_VISIBILITY_ALL
            } else {
                CARD_VISIBILITY_SAFE_MODE
            };
            update(
                ctx,
                &settings,
                &[
                    ("manual_card_visibility", Value::from(mode)),
                    ("pay_mode", Value::Bool(true)),
                ],
            )
            .await;
            show_gateway_settings(&event).await?;
        }
        "maar_rules_menu" => {
            let (text, buttons) = maar_menu(ctx).await?;
            event.edit(text).buttons(buttons).await?;
        }
        "maar_add" => {
            set_step_and_edit(
                &event,
                "maar_add_min",
                tr("admin_payment.rule_min_prompt", &[]),
                keyboards::maar_add_back_button(),
            )
            .await?;
        }
        _ if data.starts_with("maar_view:") => {
            maar_show_rule(&event, id_part(data)?).await?;
        }
        _ if data.starts_with("maar_toggle:") => {
            let rule_id = id_part(data)?;
            if let Some(rule) = maar::get(db, rule_id).await? {
                maar::update(db, rule_id, vec![("is_active", SqlValue::from(!rule.is_active))]).await?;
            }
            maar_show_rule(&event, rule_id).await?;
        }
        _ if data.starts_with("maar_delete:") => {
            maar::delete(db, id_part(data)?).await?;
            maar::renumber_sort_orders(db).await?;
            let (text, buttons) = maar_menu(ctx).await?;
            event.edit(text).buttons(buttons).await?;
        }
        _ if data.starts_with("maar_up:") || data.starts_with("maar_down:") => {
            let rule_id = id_part(data)?;
            let rules = maar::get_all(db, false).await?;
            let idx = rules
                .iter()
                .position(|rule| rule.id == rule_id)
                .ok_or_else(|| anyhow::anyhow!("StopIteration"))?;
            let swap_index = if data.starts_with("maar_up:") {
                idx.checked_sub(1)
            } else {
                Some(idx + 1)
            };
            if let Some(other) = swap_index.and_then(|index| rules.get(index)) {
                maar::swap_sort_order(db, rule_id, other.id).await?;
            }
            maar_show_rule(&event, rule_id).await?;
        }
        _ if data.starts_with("maar_edit_min:")
            || data.starts_with("maar_edit_max:")
            || data.starts_with("maar_edit_delay:") =>
        {
            let rule_id = id_part(data)?;
            let step = data.rsplit_once(':').map_or(data, |(head, _)| head);
            state::set_data(ctx, user_id, "maar_rule_id", rule_id).await;
            set_step_and_edit(
                &event,
                step,
                tr("admin_payment.rule_new_value_prompt", &[]),
                keyboards::maar_edit_back_button(rule_id),
            )
            .await?;
        }
        "set_manual_limits" => {
            set_step_and_edit(
                &event,
                "set_manual_min",
                tr("admin_payment.manual_min_prompt", &[]),
                keyboards::back_to_settings_card_row(),
            )
            .await?;
        }
        "set_auto_limits" => {
            set_step_and_edit(
                &event,
                "set_auto_min",
                tr("admin_payment.auto_min_prompt", &[]),
                keyboards::back_to_auto_card_row(),
            )
            .await?;
        }
        "set_crypto_limits" => {
            set_step_and_edit(
                &event,
                "set_crypto_min",
                tr("admin_payment.crypto_min_prompt", &[]),
                keyboards::back_to_settings_card_row(),
            )
            .await?;
        }
        "auto_card_menu" => {
            state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
            show_auto_card_menu(&event).await?;
        }
        "toggle_auto_card" => {
            toggle_flag(&event, "auto_cart").await?;
            show_auto_card_menu(&event).await?;
        }
        "toggle_auto_card_visibility" => {
            let settings = require_settings(ctx).await?;
            let mode = if texts::auto_card_safe_mode_only(&settings) {
                CARD_VISIBILITY_ALL
            } else {
                CARD_VISIBILITY_SAFE_MODE
            };
            update(ctx, &settings, &[("auto_card_visibility", Value::from(mode))]).await;
            show_auto_card_menu(&event).await?;
        }
        "sms_webhook_menu" | "sms_webhook_show_key" => {
            show_sms_webhook_menu(&event, data == "sms_webhook_show_key", None).await?;
        }
        "sms_webhook_rotate" => {
            event
                .edit(tr("admin_payment.sms_rotate_confirm", &[]))
                .buttons(keyboards::sms_webhook_rotate_confirm_buttons())
                .await?;
        }
        "sms_webhook_rotate_confirm" => {
            if secrets::rotate(db, SECRET_SMS_WEBHOOK).await.is_err() {
                event
                    .answer_alert(tr("admin_payment.sms_rotate_failed", &[]))
                    .await?;
                show_sms_webhook_menu(&event, false, None).await?;
                return Ok(());
            }
            show_sms_webhook_menu(&event, true, Some(&tr("admin_payment.sms_rotated", &[]))).await?;
        }
        "sms_webhook_guide_forapp" | "sms_webhook_guide_smsf" => {
            let url = webhook_url(ctx);
            let key = get_sms_webhook_secret();
            let text = if data == "sms_webhook_guide_forapp" {
                texts::sms_webhook_forapp_guide(url.as_deref(), &key)
            } else {
                texts::sms_webhook_smsforwarder_guide(url.as_deref(), &key)
            };
            event
                .edit(text)
                .buttons(keyboards::sms_webhook_back_row())
                .link_preview(false)
                .await?;
        }
        "set_reseller_min_wallet" => {
            let settings = require_settings(ctx).await?;
            let current = sint(&settings, "reseller_min_wallet_balance");
            set_step_and_edit(
                &event,
                "set_reseller_min_wallet",
                tr(
                    "admin_payment.reseller_min_wallet_prompt",
                    &[("amount", &fmt_int_commas(current))],
                ),
                keyboards::back_to_settings_card_row(),
            )
            .await?;
        }
        "bonus_settings_menu" => edit_bonus_menu(&event).await?,
        "toggle_manual_bonus" | "toggle_auto_bonus" | "toggle_stars_bonus" | "toggle_crypto_bonus" => {
            let kind = data
                .strip_prefix("toggle_")
                .and_then(|rest| rest.strip_suffix("_bonus"))
                .unwrap_or_default();
            toggle_flag(&event, &format!("{kind}_bonus_enabled")).await?;
            edit_bonus_menu(&event).await?;
        }
        "set_manual_bonus_percent" => {
            set_step_and_edit(
                &event,
                data,
                tr("admin_payment.manual_bonus_prompt", &[]),
                keyboards::back_to_bonus_menu_button(),
            )
            .await?;
        }
        "set_auto_bonus_percent" => {
            set_step_and_edit(
                &event,
                data,
                tr("admin_payment.auto_bonus_prompt", &[]),
                keyboards::back_to_bonus_menu_button(),
            )
            .await?;
        }
        "set_stars_bonus_percent" => {
            set_step_and_edit(
                &event,
                data,
                tr("admin_payment.stars_bonus_prompt", &[]),
                keyboards::back_to_bonus_menu_button(),
            )
            .await?;
        }
        "set_crypto_bonus_percent" => {
            set_step_and_edit(
                &event,
                data,
                tr("admin_payment.crypto_bonus_prompt", &[]),
                keyboards::back_to_bonus_menu_button(),
            )
            .await?;
        }
        _ if data.starts_with("BackTOSettingsCardToCard") => {
            state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
            show_gateway_settings(&event).await?;
        }
        _ => {}
    }
    Ok(())
}

fn non_empty(value: Option<&String>) -> Option<&str> {
    value.filter(|v| !v.is_empty()).map(String::as_str)
}

struct CaptionInput {
    header: LogText,
    new_balance: Option<i64>,
    bonus: i64,
    total: Option<i64>,
    bonus_percent: i64,
    completed_at: Option<i64>,
}

async fn review_caption(
    event: &CallbackEvent,
    tx: &Transaction,
    input: CaptionInput,
) -> anyhow::Result<String> {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let reduser = user_repo::read_user(db, tx.user_id).await?;
    let telegram_user = ctx.tg.get_user(tx.user_id).await.ok();
    let current = message_text(ctx, event.chat_id(), i64::from(event.message_id())).await;
    let caption = ManualCardCaption {
        user_id: tx.user_id,
        amount: tx.amount,
        header: input.header,
        user_amount: reduser.as_ref().and_then(|u| u.amount),
        user_number: reduser.as_ref().and_then(|u| u.number.as_deref()),
        user_exists: reduser.is_some(),
        first_name: telegram_user
            .as_ref()
            .and_then(|u| non_empty(u.first_name.as_ref())),
        last_name: telegram_user
            .as_ref()
            .and_then(|u| non_empty(u.last_name.as_ref())),
        username: telegram_user
            .as_ref()
            .and_then(|u| non_empty(u.username.as_ref())),
        new_balance: input.new_balance,
        bonus: input.bonus,
        total: input.total,
        bonus_percent: input.bonus_percent,
        created_at: Some(tx.created_at),
        completed_at: input.completed_at,
        from_webapp: is_webapp_receipt_log(current.as_deref()),
    };
    let log = build_manual_card_log_caption(db, &caption).await?;
    Ok(ctx.render_log_caption(log).await)
}

async fn custom_text(
    ctx: &Ctx,
    user_id: i64,
    key: &str,
    fields: &[(&str, String)],
) -> anyhow::Result<String> {
    format_named(&bot_text(ctx, user_id, key).await, fields)
}

fn single_button(text: &str) -> InlineRows {
    vec![vec![InlineButton::inline(text, "no_action")]]
}

async fn balance_f64(ctx: &Ctx, user_id: i64) -> anyhow::Result<f64> {
    Ok(user_repo::get_money(&ctx.app.db, user_id).await? as f64)
}

async fn close_transaction(ctx: &Ctx, tx_id: i64, status: TransactionStatus) -> anyhow::Result<Option<i64>> {
    let db = &ctx.app.db;
    let completed_at = pgb_core::time::now_secs();
    let values: Vec<(&str, SqlValue)> =
        vec![("status", status.into()), ("completed_at", completed_at.into())];
    // An approval may have landed since the row was read, so only a pending row is closed.
    let tail = "WHERE id = ? AND status = ?";
    let binds = vec![tx_id.into(), TransactionStatus::Pending.into()];
    let mut conn = db.pool().acquire().await?;
    let closed = dbx::update::<Transaction>(db, &mut conn, values, tail, binds).await?;
    Ok((closed > 0).then_some(completed_at))
}

fn is_pending(tx: &Transaction) -> bool {
    tx.status == TransactionStatus::Pending
}

async fn confirm_transaction(event: &CallbackEvent, tx_id: i64) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let tx = transactions::get(db, tx_id).await?;
    let Some(tx) = tx.filter(is_pending) else {
        event
            .answer_alert(tr("admin_payment.transaction_already_reviewed", &[]))
            .await?;
        return stop_propagation();
    };
    let settings = require_settings(ctx).await?;
    let bonus_percent = settings.get_i64("manual_bonus_percent").unwrap_or(0);
    let Some(result) =
        transactions::approve_manual(db, &tx, settings.flag("manual_bonus_enabled"), bonus_percent).await?
    else {
        event
            .answer_alert(tr("admin_payment.transaction_already_reviewed", &[]))
            .await?;
        return stop_propagation();
    };
    let admin_message = review_caption(
        event,
        &tx,
        CaptionInput {
            header: LogText::t("admin_logs.payment_approved", &[]),
            new_balance: Some(result.new_balance),
            bonus: result.bonus,
            total: Some(result.total),
            bonus_percent,
            completed_at: Some(result.completed_at),
        },
    )
    .await?;
    event
        .edit(admin_message)
        .buttons(single_button(
            &ctx.render_log_button(LogText::t("admin_logs.payment_approved_button", &[]))
                .await,
        ))
        .await?;
    if direct_pay::try_fulfill_after_manual_credit(ctx, tx.id, tx.user_id).await? {
        return Ok(());
    }
    let bonus_line = if result.bonus > 0 {
        fa_with(
            "admin_payment.approved_bonus_line",
            &[
                ("bonus", &fmt_int_commas(result.bonus)),
                ("percent", &sval(&settings, "manual_bonus_percent")),
                ("total", &fmt_int_commas(result.total)),
            ],
        )
    } else {
        String::new()
    };
    let user_message = custom_text(
        ctx,
        tx.user_id,
        "manual_card_approved_message",
        &[
            ("user_id", tx.user_id.to_string()),
            ("amount", fmt_int_commas(tx.amount)),
            ("bonus_line", bonus_line),
        ],
    )
    .await?;
    send_to(ctx, tx.user_id, user_message)
        .buttons(keyboards::no_action_balance_button(result.new_balance))
        .await?;
    Ok(())
}

async fn reject_transaction(event: &CallbackEvent, tx_id: i64) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let Some(tx) = transactions::get(db, tx_id).await?.filter(is_pending) else {
        event
            .answer_alert(tr("admin_payment.transaction_already_reviewed", &[]))
            .await?;
        return stop_propagation();
    };
    let Some(completed_at) = close_transaction(ctx, tx_id, TransactionStatus::Rejected).await? else {
        event
            .answer_alert(tr("admin_payment.transaction_already_reviewed", &[]))
            .await?;
        return stop_propagation();
    };
    maar::cancel_schedule(db, tx_id).await?;
    direct_pay::cancel_after_manual_reject(ctx, tx_id, tx.user_id).await;
    let admin_message = review_caption(
        event,
        &tx,
        CaptionInput {
            header: LogText::t("admin_logs.payment_rejected", &[]),
            new_balance: None,
            bonus: 0,
            total: None,
            bonus_percent: 0,
            completed_at: Some(completed_at),
        },
    )
    .await?;
    event
        .edit(admin_message)
        .buttons(single_button(
            &ctx.render_log_button(LogText::t("admin_logs.payment_rejected_button", &[]))
                .await,
        ))
        .await?;
    let user_message = custom_text(
        ctx,
        tx.user_id,
        "manual_card_rejected_message",
        &[("amount", fmt_int_commas(tx.amount))],
    )
    .await?;
    send_to(ctx, tx.user_id, user_message)
        .buttons(keyboards::tx_reject_user_balance_button(
            balance_f64(ctx, tx.user_id).await?,
        ))
        .await?;
    Ok(())
}

async fn callback_transaction_review(event: CallbackEvent) -> HandlerResult {
    let data = event.data_str();
    if data.starts_with("confirm_transaction") {
        confirm_transaction(&event, id_part(&data)?).await?;
    } else if data.starts_with("reject_transaction") {
        reject_transaction(&event, id_part(&data)?).await?;
    }
    stop_propagation()
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().func_sync(|event| {
            event.bot().is_admin(event.sender_id()) && is_settings_payment_callback(&event.data_str())
        }),
        callback_settings_payment,
    )?;
    kenzo.on_callback(
        CallbackFilter::new().func_sync(|event| {
            if !event.bot().is_admin(event.sender_id()) {
                return false;
            }
            let data = event.data_str();
            REVIEW_PREFIXES.iter().any(|prefix| data.starts_with(prefix))
        }),
        callback_transaction_review,
    )?;
    Ok(())
}
