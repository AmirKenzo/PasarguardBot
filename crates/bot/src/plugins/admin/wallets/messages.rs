use std::collections::HashSet;

use pgb_core::i18n::{is_text, tr};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{user as user_repo, wallets as wallet_repo};
use pgb_services::Ctx;

use super::keyboards::{
    edit_wallet_type_buttons, group_charge_confirm_buttons, group_charge_menu_buttons,
    group_reset_menu_buttons, user_new_balance_button,
};
use super::states::{
    ADD_WALLET_ADDRESS_STEP, ADD_WALLET_API_KEY_STEP, BALANCE_ADMIN_STEPS, BALANCE_MENU_KEYS,
    DELETE_WALLET_SELECT_STEP, EDIT_WALLET_ADDRESS_STEP, EDIT_WALLET_API_KEY_STEP, GROUP_CHARGE_AMOUNT_STEP,
    SETTINGS_CARD_TO_CARD_STEP, WALLET_STEPS,
};
use super::texts::{self, requires_api_key};
use crate::framework::{
    EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder, stop_propagation,
};
use crate::keyboards::admin::{panel_admin_buttons, panel_back};
use crate::plugins::PluginContext;
use crate::plugins::admin::plans::service::{int_or_err, is_number, state_text};
use crate::shared::utils::pytext::is_decimal;
use crate::state;

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins.clone())
            .func(wallet_message_filter),
        wallet_message_handler,
    )?;
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(balance_admin_message_filter),
        balance_message_handler,
    )?;
    Ok(())
}

pub async fn get_wallets_menu_text(ctx: &Ctx) -> String {
    let wallets = wallet_repo::get_all_wallets(&ctx.app.db).await;
    if wallets.is_empty() {
        return tr("admin_wallets.menu_empty", &[]);
    }
    let mut menu_text = tr("admin_wallets.menu_header", &[]);
    for wallet in &wallets {
        menu_text.push_str(&texts::wallet_menu_line(wallet));
    }
    menu_text.push_str(&tr("admin_wallets.menu_footer", &[]));
    menu_text
}

fn send_to(event: &MessageEvent, chat: i64, text: impl Into<String>) -> SendBuilder {
    SendBuilder::new(event.client().clone(), chat, text)
}

async fn reset_to_settings(ctx: &Ctx, user_id: i64) {
    state::clear_user(ctx, user_id).await;
    state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
}

async fn wallet_message_filter(event: MessageEvent) -> bool {
    state::get_step(event.ctx(), event.sender_id())
        .await
        .is_some_and(|step| WALLET_STEPS.contains(&step.as_str()))
}

async fn edit_wallet_id(ctx: &Ctx, user_id: i64) -> anyhow::Result<i64> {
    let raw = state_text(ctx, user_id, "edit_wallet_id")
        .await
        .ok_or_else(|| anyhow::anyhow!("int() argument must be a string or a number, not 'NoneType'"))?;
    int_or_err(&raw)
}

async fn wallet_message_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let msg = event.text().to_string();
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();

    if step == ADD_WALLET_ADDRESS_STEP && !msg.is_empty() {
        let Some(wallet_type) = state_text(ctx, user_id, "wallet_type").await else {
            event
                .respond(tr("admin_wallets.wallet_type_missing", &[]))
                .await?;
            reset_to_settings(ctx, user_id).await;
            return Ok(());
        };
        state::set_data(ctx, user_id, "wallet_address", msg.as_str()).await;
        state::set_step(ctx, user_id, ADD_WALLET_API_KEY_STEP).await;
        event.respond(texts::wallet_api_key_prompt(&wallet_type)).await?;
    } else if step == ADD_WALLET_API_KEY_STEP && !msg.is_empty() {
        let address = state_text(ctx, user_id, "wallet_address").await;
        let wallet_type = state_text(ctx, user_id, "wallet_type").await;
        let (Some(address), Some(wallet_type)) = (address, wallet_type) else {
            event
                .respond(tr("admin_wallets.wallet_info_missing", &[]))
                .await?;
            reset_to_settings(ctx, user_id).await;
            return Ok(());
        };
        let api_key = (msg != "/skip").then_some(msg.as_str());
        if requires_api_key(&wallet_type) && api_key.is_none() {
            event.respond(texts::wallet_api_key_prompt(&wallet_type)).await?;
            return Ok(());
        }
        if wallet_repo::get_wallet_by_type(db, &wallet_type).await.is_some() {
            event.respond(texts::wallet_duplicate_error(&wallet_type)).await?;
            reset_to_settings(ctx, user_id).await;
            return Ok(());
        }
        let wallet = wallet_repo::create_wallet(db, &address, &wallet_type, api_key).await;
        reset_to_settings(ctx, user_id).await;
        if wallet.is_some() {
            event.respond(texts::wallet_added_success(&wallet_type)).await?;
        } else {
            event.respond(tr("admin_wallets.wallet_add_failed", &[])).await?;
        }
    } else if step == EDIT_WALLET_ADDRESS_STEP && !msg.is_empty() {
        let wallet_id = edit_wallet_id(ctx, user_id).await?;
        state::set_data(ctx, user_id, "edit_wallet_address_value", msg.as_str()).await;
        let wallet = wallet_repo::get_wallet_by_id(db, wallet_id)
            .await
            .ok_or_else(|| anyhow::anyhow!("'NoneType' object has no attribute 'type'"))?;
        let existing_types: HashSet<String> = wallet_repo::get_all_wallets(db)
            .await
            .into_iter()
            .filter(|w| w.id != wallet_id)
            .map(|w| w.r#type.to_uppercase())
            .collect();
        let current_type = wallet.r#type.to_uppercase();
        event
            .respond(texts::wallet_type_select_prompt(&wallet.r#type))
            .buttons(edit_wallet_type_buttons(
                wallet_id,
                &existing_types,
                &current_type,
            ))
            .await?;
    } else if step == EDIT_WALLET_API_KEY_STEP && !msg.is_empty() {
        let wallet_id = edit_wallet_id(ctx, user_id).await?;
        let address = state_text(ctx, user_id, "edit_wallet_address_value").await;
        let wallet_type = state_text(ctx, user_id, "edit_wallet_type_value").await;
        let (Some(address), Some(wallet_type)) = (address, wallet_type) else {
            event
                .respond(tr("admin_wallets.wallet_info_missing", &[]))
                .await?;
            reset_to_settings(ctx, user_id).await;
            return Ok(());
        };
        if let Some(existing) = wallet_repo::get_wallet_by_type(db, &wallet_type).await
            && existing.id != wallet_id
        {
            event
                .respond(texts::wallet_type_change_blocked(&wallet_type))
                .await?;
            reset_to_settings(ctx, user_id).await;
            return Ok(());
        }
        let api_key = (msg != "/skip").then_some(msg.as_str());
        if requires_api_key(&wallet_type) && msg == "/skip" {
            let current = wallet_repo::get_wallet_by_id(db, wallet_id).await;
            let has_key = current
                .and_then(|wallet| wallet.api_key)
                .is_some_and(|key| !py_strip(&key).is_empty());
            if !has_key {
                event
                    .respond(texts::wallet_api_key_edit_prompt(
                        &wallet_type,
                        &tr("admin_wallets.api_key_not_set", &[]),
                    ))
                    .await?;
                return Ok(());
            }
        }
        let wallet =
            wallet_repo::update_wallet(db, wallet_id, Some(&address), Some(&wallet_type), api_key).await;
        reset_to_settings(ctx, user_id).await;
        if wallet.is_some() {
            event.respond(texts::wallet_updated_success(&wallet_type)).await?;
        } else {
            event
                .respond(tr("admin_wallets.wallet_update_failed", &[]))
                .await?;
        }
    } else if step == DELETE_WALLET_SELECT_STEP && is_decimal(&msg) {
        let wallet_id = int_or_err(&msg)?;
        let deleted = wallet_repo::delete_wallet(db, wallet_id).await;
        reset_to_settings(ctx, user_id).await;
        if deleted {
            event.respond(tr("admin_wallets.wallet_deleted", &[])).await?;
        } else {
            event
                .respond(tr("admin_wallets.wallet_delete_failed", &[]))
                .await?;
        }
    }
    Ok(())
}

async fn balance_admin_message_filter(event: MessageEvent) -> bool {
    let msg = py_strip(event.text());
    if BALANCE_MENU_KEYS.iter().any(|key| is_text(key, msg)) {
        return true;
    }
    state::get_step(event.ctx(), event.sender_id())
        .await
        .is_some_and(|step| BALANCE_ADMIN_STEPS.contains(&step.as_str()))
}

struct BalanceChange<'a> {
    username: &'a str,
    new_amount: i64,
    admin_text: String,
    user_text: String,
}

async fn notify_balance_change(event: &MessageEvent, change: BalanceChange<'_>) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let target = int_or_err(change.username)?;
    send_to(event, user_id, change.admin_text)
        .buttons(panel_admin_buttons(&ctx.app.config.webapp_url))
        .await?;
    // The balance already changed, so a user who blocked the bot must not fail this step.
    if let Err(err) = send_to(event, target, change.user_text)
        .buttons(user_new_balance_button(change.new_amount))
        .await
    {
        tracing::warn!("failed to tell user {target} about a balance change: {err}");
    }
    Ok(())
}

async fn update_money(ctx: &Ctx, admin_id: i64, username: &str, money: i64) -> anyhow::Result<i64> {
    let user = int_or_err(username)?;
    user_repo::add_money(
        &ctx.app.db,
        user,
        money,
        &Change::new(Reason::AdminAdjust).by(admin_id),
    )
    .await?
    .ok_or_else(|| anyhow::anyhow!("int() argument must be a string or a number, not 'NoneType'"))
}

async fn balance_message_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let msg = py_strip(event.text()).to_string();
    let user_id = event.sender_id();
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();

    if is_text("admin_menu.add_balance", &msg) {
        send_to(&event, user_id, tr("admin_wallets.user_id_prompt", &[]))
            .buttons(panel_back())
            .await?;
        state::set_step(ctx, user_id, "addMoney").await;
        return stop_propagation();
    }

    if step == "addMoney" {
        state::set_data(ctx, user_id, "amount_username", msg.as_str()).await;
        state::set_step(ctx, user_id, "amount_username").await;
        send_to(&event, user_id, tr("admin_wallets.add_amount_prompt", &[]))
            .buttons(panel_back())
            .await?;
        return stop_propagation();
    }

    if step == "amount_username" {
        let username = state_text(ctx, user_id, "amount_username")
            .await
            .unwrap_or_default();
        if !is_number(&msg) {
            tracing::info!("invalid amount entered");
            return stop_propagation();
        }
        let amount = int_or_err(&msg)?;
        state::set_step(ctx, user_id, "panel").await;
        let new_amount = update_money(ctx, user_id, &username, amount).await?;
        notify_balance_change(
            &event,
            BalanceChange {
                username: &username,
                new_amount,
                admin_text: texts::balance_added_admin_message(&username, amount, new_amount),
                user_text: texts::balance_added_user_message(&username, amount, new_amount),
            },
        )
        .await?;
        state::clear_user(ctx, user_id).await;
        return stop_propagation();
    }

    if is_text("admin_menu.deduct_balance", &msg) {
        send_to(&event, user_id, tr("admin_wallets.user_id_prompt", &[]))
            .buttons(panel_back())
            .await?;
        state::set_step(ctx, user_id, "KasrMoney").await;
        return stop_propagation();
    }

    if step == "KasrMoney" {
        state::set_data(ctx, user_id, "amount_username", msg.as_str()).await;
        state::set_step(ctx, user_id, "Kasr_amount_username").await;
        send_to(&event, user_id, tr("admin_wallets.deduct_amount_prompt", &[]))
            .buttons(panel_back())
            .await?;
        return stop_propagation();
    }

    if step == "Kasr_amount_username" {
        let username = state_text(ctx, user_id, "amount_username")
            .await
            .unwrap_or_default();
        if !is_number(&msg) {
            tracing::info!("invalid amount entered");
            return stop_propagation();
        }
        let amount = int_or_err(&msg)?;
        state::set_step(ctx, user_id, "panel").await;
        let new_amount = update_money(ctx, user_id, &username, -amount).await?;
        notify_balance_change(
            &event,
            BalanceChange {
                username: &username,
                new_amount,
                admin_text: texts::balance_deducted_admin_message(&username, amount, new_amount),
                user_text: texts::balance_deducted_user_message(&username, amount, new_amount),
            },
        )
        .await?;
        state::clear_user(ctx, user_id).await;
        return stop_propagation();
    }

    if is_text("admin_menu.group_charge", &msg) {
        send_to(&event, user_id, tr("admin_wallets.group_charge_menu", &[]))
            .buttons(group_charge_menu_buttons())
            .await?;
        return stop_propagation();
    }

    if step == GROUP_CHARGE_AMOUNT_STEP {
        let charge_type = state_text(ctx, user_id, "group_charge_type").await;
        if !is_number(&msg) {
            send_to(
                &event,
                user_id,
                tr("admin_wallets.group_charge_not_a_number", &[]),
            )
            .buttons(panel_back())
            .await?;
            return stop_propagation();
        }
        let amount = int_or_err(&msg)?;
        if amount <= 0 {
            send_to(
                &event,
                user_id,
                tr("admin_wallets.group_charge_not_positive", &[]),
            )
            .buttons(panel_back())
            .await?;
            return stop_propagation();
        }
        state::set_data(ctx, user_id, "group_charge_amount_value", amount.to_string()).await;
        let user_type_text = if charge_type.as_deref() == Some("all") {
            tr("admin_wallets.all_users", &[])
        } else {
            tr("admin_wallets.active_service_users", &[])
        };
        let charge_type = charge_type.unwrap_or_else(|| "None".to_string());
        send_to(
            &event,
            user_id,
            texts::group_charge_confirmation(&user_type_text, amount),
        )
        .buttons(group_charge_confirm_buttons(&charge_type, amount))
        .await?;
        state::set_step(ctx, user_id, "panel").await;
        state::delete_data(ctx, user_id, "group_charge_type").await;
        state::delete_data(ctx, user_id, "group_charge_amount_value").await;
        return stop_propagation();
    }

    if is_text("admin_menu.reset_trials", &msg) {
        send_to(&event, user_id, tr("admin_wallets.group_reset_menu", &[]))
            .buttons(group_reset_menu_buttons())
            .await?;
        return stop_propagation();
    }
    Ok(())
}
