use pgb_core::i18n::tr;
use std::collections::HashSet;

use pgb_domain::models::User;
use pgb_domain::repo::wallet_ledger::{Change, Reason};
use pgb_domain::repo::{services as service_repo, user as user_repo, wallets as wallet_repo};
use pgb_services::Ctx;
use pgb_services::payments::support::log_type;

use super::keyboards::{
    group_charge_back_button, group_reset_confirm_buttons, wallet_action_list_buttons,
    wallet_management_back_button, wallet_type_buttons, wallets_menu_buttons,
};
use super::messages::get_wallets_menu_text;
use super::states::{
    EDIT_WALLET_ADDRESS_STEP, EDIT_WALLET_API_KEY_STEP, GROUP_CHARGE_AMOUNT_STEP, SETTINGS_CARD_TO_CARD_STEP,
    WALLET_MANAGEMENT_CALLBACK,
};
use super::texts::{self, ChargeSummary, ResetSummary};
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::keyboards::admin::panel_admin_buttons;
use crate::plugins::PluginContext;
use crate::plugins::admin::plans::service::{int_or_err, state_text};
use crate::state;
use crate::state::lock::{acquire_user_lock, release_user_lock};

const GROUP_CHARGE_LOCK_SECS: i64 = 86400;

const WALLET_EXACT: [&str; 5] = [
    WALLET_MANAGEMENT_CALLBACK,
    "add_wallet",
    "list_wallets",
    "edit_wallet_menu",
    "delete_wallet_menu",
];
const WALLET_PREFIXES: [&str; 4] = [
    "select_wallet_type:",
    "edit_wallet:",
    "edit_select_wallet_type:",
    "delete_wallet:",
];
const BALANCE_PREFIXES: [&str; 4] = [
    "group_charge:",
    "group_charge_confirm:",
    "group_reset:",
    "group_reset_confirm:",
];

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    let wallet_admins = admins.clone();
    kenzo.on_callback(
        CallbackFilter::new().func_sync(move |event| {
            if !wallet_admins.contains(&event.sender_id()) {
                return false;
            }
            let data = event.data_str();
            WALLET_EXACT.contains(&data.as_str())
                || WALLET_PREFIXES.iter().any(|prefix| data.starts_with(prefix))
        }),
        wallet_callback_handler,
    )?;
    kenzo.on_callback(
        CallbackFilter::new().func_sync(move |event| {
            if !admins.contains(&event.sender_id()) {
                return false;
            }
            let data = event.data_str();
            data == "group_charge_cancel"
                || data == "group_reset_cancel"
                || BALANCE_PREFIXES.iter().any(|prefix| data.starts_with(prefix))
        }),
        balance_callback_handler,
    )?;
    Ok(())
}

fn part<'a>(parts: &[&'a str], index: usize) -> anyhow::Result<&'a str> {
    parts
        .get(index)
        .copied()
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))
}

async fn wallet_callback_handler(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let data = event.data_str();
    let parts: Vec<&str> = data.split(':').collect();

    if data == WALLET_MANAGEMENT_CALLBACK {
        let text = get_wallets_menu_text(ctx).await;
        let buttons = wallets_menu_buttons(ctx).await;
        event.edit(text).buttons(buttons).await?;
    } else if data == "add_wallet" {
        let existing_types: HashSet<String> = wallet_repo::get_all_wallets(db)
            .await
            .into_iter()
            .map(|w| w.r#type.to_uppercase())
            .collect();
        let mut buttons = wallet_type_buttons(&existing_types);
        if buttons.is_empty() {
            event
                .edit(tr("admin_wallets.all_types_exist", &[]))
                .buttons(wallet_management_back_button())
                .await?;
        } else {
            buttons.extend(wallet_management_back_button());
            event
                .edit(tr("admin_wallets.select_type", &[]))
                .buttons(buttons)
                .await?;
        }
    } else if data.starts_with("select_wallet_type:") {
        let wallet_type = part(&parts, 1)?;
        state::set_data(ctx, user_id, "wallet_type", wallet_type).await;
        state::set_step(ctx, user_id, super::states::ADD_WALLET_ADDRESS_STEP).await;
        event
            .edit(texts::wallet_address_prompt(wallet_type))
            .buttons(wallet_management_back_button())
            .await?;
    } else if data == "list_wallets" {
        let wallets = wallet_repo::get_all_wallets(db).await;
        let text = if wallets.is_empty() {
            tr("admin_wallets.list_empty", &[])
        } else {
            let mut text = tr("admin_wallets.list_header", &[]);
            for wallet in &wallets {
                text.push_str(&texts::wallet_list_entry(wallet));
            }
            text
        };
        event.edit(text).buttons(wallet_management_back_button()).await?;
    } else if data == "edit_wallet_menu" || data == "delete_wallet_menu" {
        let wallets = wallet_repo::get_all_wallets(db).await;
        if wallets.is_empty() {
            event
                .edit(tr("admin_wallets.list_empty", &[]))
                .buttons(wallet_management_back_button())
                .await?;
        } else {
            let (prompt, prefix) = if data == "edit_wallet_menu" {
                (tr("admin_wallets.select_wallet_to_edit", &[]), "edit_wallet")
            } else {
                (tr("admin_wallets.select_wallet_to_delete", &[]), "delete_wallet")
            };
            event
                .edit(prompt)
                .buttons(wallet_action_list_buttons(&wallets, prefix))
                .await?;
        }
    } else if data.starts_with("edit_wallet:") {
        let wallet_id = int_or_err(part(&parts, 1)?)?;
        match wallet_repo::get_wallet_by_id(db, wallet_id).await {
            Some(wallet) => {
                state::set_data(ctx, user_id, "edit_wallet_id", wallet_id.to_string()).await;
                state::set_step(ctx, user_id, EDIT_WALLET_ADDRESS_STEP).await;
                event
                    .edit(texts::wallet_edit_text(&wallet))
                    .buttons(wallet_management_back_button())
                    .await?;
            }
            None => {
                event
                    .edit(tr("admin_wallets.wallet_not_found", &[]))
                    .buttons(wallet_management_back_button())
                    .await?;
            }
        }
    } else if data.starts_with("edit_select_wallet_type:") {
        let wallet_id = int_or_err(part(&parts, 1)?)?;
        let wallet_type = part(&parts, 2)?;
        if state_text(ctx, user_id, "edit_wallet_address_value")
            .await
            .is_none()
        {
            event
                .respond(tr("admin_wallets.wallet_info_missing", &[]))
                .await?;
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, SETTINGS_CARD_TO_CARD_STEP).await;
            return Ok(());
        }
        state::set_data(ctx, user_id, "edit_wallet_type_value", wallet_type).await;
        state::set_step(ctx, user_id, EDIT_WALLET_API_KEY_STEP).await;
        let wallet = wallet_repo::get_wallet_by_id(db, wallet_id)
            .await
            .ok_or_else(|| anyhow::anyhow!("'NoneType' object has no attribute 'api_key'"))?;
        event
            .edit(texts::wallet_api_key_edit_prompt(
                wallet_type,
                &texts::wallet_api_status(&wallet),
            ))
            .buttons(wallet_management_back_button())
            .await?;
    } else if data.starts_with("delete_wallet:") {
        let wallet_id = int_or_err(part(&parts, 1)?)?;
        match wallet_repo::get_wallet_by_id(db, wallet_id).await {
            Some(wallet) => {
                wallet_repo::delete_wallet(db, wallet_id).await;
                let text = get_wallets_menu_text(ctx).await;
                let buttons = wallets_menu_buttons(ctx).await;
                event
                    .edit(texts::wallet_deleted_inline(&wallet.r#type) + &text)
                    .buttons(buttons)
                    .await?;
            }
            None => {
                event
                    .edit(tr("admin_wallets.wallet_not_found", &[]))
                    .buttons(wallet_management_back_button())
                    .await?;
            }
        }
    }
    stop_propagation()
}

async fn edit_with_admin_panel(event: &CallbackEvent, text: impl Into<String>) -> HandlerResult {
    let text = text.into();
    let keyboard = panel_admin_buttons(&event.ctx().app.config.webapp_url);
    if event.edit(text.clone()).buttons(keyboard).await.is_err() {
        // Telegram only accepts inline markup on edits.
        event.edit(text).await?;
    }
    Ok(())
}

fn user_type_label(kind: &str) -> String {
    if kind == "all" {
        tr("admin_wallets.all_users", &[])
    } else {
        tr("admin_wallets.active_service_users", &[])
    }
}

async fn active_service_ids(ctx: &Ctx) -> Result<Vec<i64>, String> {
    service_repo::get_unique_user_ids(&ctx.app.db)
        .await
        .map(|ids| ids.into_iter().flatten().collect())
}

async fn reset_targets(
    event: &CallbackEvent,
    reset_type: &str,
) -> anyhow::Result<Option<(Vec<User>, Vec<User>)>> {
    let ctx = event.ctx();
    let tested_users = user_repo::get_users_with_tested(&ctx.app.db).await?;
    if tested_users.is_empty() {
        edit_with_admin_panel(event, tr("admin_wallets.no_tested_users", &[])).await?;
        return Ok(None);
    }
    let users_to_reset = if reset_type == "all" {
        tested_users.clone()
    } else {
        let ids: HashSet<i64> = match active_service_ids(ctx).await {
            Ok(ids) => ids.into_iter().collect(),
            Err(err) => {
                edit_with_admin_panel(event, texts::group_reset_users_error(&err)).await?;
                return Ok(None);
            }
        };
        tested_users
            .iter()
            .filter(|user| ids.contains(&user.id))
            .cloned()
            .collect()
    };
    if users_to_reset.is_empty() {
        edit_with_admin_panel(event, tr("admin_wallets.no_tested_active_users", &[])).await?;
        return Ok(None);
    }
    Ok(Some((tested_users, users_to_reset)))
}

async fn balance_callback_handler(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let data = event.data_str();
    let parts: Vec<&str> = data.split(':').collect();

    if data.starts_with("group_charge:") {
        let charge_type = part(&parts, 1)?;
        state::set_data(ctx, user_id, "group_charge_type", charge_type).await;
        state::set_step(ctx, user_id, GROUP_CHARGE_AMOUNT_STEP).await;
        event
            .edit(texts::group_charge_amount_prompt(&user_type_label(charge_type)))
            .buttons(group_charge_back_button())
            .await?;
        return stop_propagation();
    }

    if data == "group_charge_cancel" {
        state::delete_data(ctx, user_id, "group_charge_type").await;
        state::delete_data(ctx, user_id, "group_charge_amount_value").await;
        state::set_step(ctx, user_id, "panel").await;
        edit_with_admin_panel(&event, tr("admin_wallets.group_charge_cancelled", &[])).await?;
        return stop_propagation();
    }

    if data.starts_with("group_charge_confirm:") {
        if parts.len() != 3 {
            event.answer_alert(tr("admin_wallets.bad_request", &[])).await?;
            return stop_propagation();
        }
        let charge_type = parts[1];
        let Ok(amount) = int_or_err(parts[2]) else {
            event
                .answer_alert(tr("admin_wallets.invalid_amount", &[]))
                .await?;
            return stop_propagation();
        };

        let (target_ids, user_type_text) = if charge_type == "all" {
            (None, tr("admin_wallets.all_users", &[]))
        } else {
            match active_service_ids(ctx).await {
                Ok(ids) => (Some(ids), tr("admin_wallets.active_service_users", &[])),
                Err(err) => {
                    edit_with_admin_panel(&event, texts::group_charge_users_error(&err)).await?;
                    return stop_propagation();
                }
            }
        };

        let total_users = user_repo::count_users(db, target_ids.as_deref()).await?;
        if total_users == 0 {
            edit_with_admin_panel(&event, tr("admin_wallets.group_charge_no_users", &[])).await?;
            return stop_propagation();
        }

        // One confirmation message charges once, however often its button is tapped.
        let lock_name = format!("group_charge:{}", event.message_id());
        let lock = acquire_user_lock(ctx, user_id, &lock_name, Some(GROUP_CHARGE_LOCK_SECS)).await;
        let Some(lock) = lock else {
            event.answer().await?;
            return stop_propagation();
        };
        if let Err(err) = event
            .edit(texts::group_charge_processing(
                &user_type_text,
                total_users,
                amount,
            ))
            .await
        {
            release_user_lock(ctx, lock).await;
            return Err(err.into());
        }

        let success_count = match user_repo::add_balance_bulk(
            db,
            amount,
            target_ids.as_deref(),
            &Change::new(Reason::AdminBulk).by(event.sender_id()),
        )
        .await
        {
            Ok(count) => i64::try_from(count).unwrap_or(i64::MAX),
            Err(err) => {
                tracing::error!("Group charge of {total_users} users failed, nothing was charged: {err}");
                0
            }
        };
        let total_users = total_users.max(success_count);
        let summary = ChargeSummary {
            user_type_text: &user_type_text,
            total_users,
            success_count,
            failed_count: total_users - success_count,
            amount,
            total_charged: success_count * amount,
        };
        edit_with_admin_panel(&event, texts::group_charge_result(&summary)).await?;
        ctx.enqueue_log_markdown(
            log_type::OTHER,
            texts::group_charge_log_message(user_id, texts::users_log_key(charge_type), &summary),
        )
        .await;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    if data.starts_with("group_reset:") {
        let reset_type = part(&parts, 1)?;
        let Some((tested_users, users_to_reset)) = reset_targets(&event, reset_type).await? else {
            return stop_propagation();
        };
        event
            .edit(texts::group_reset_confirmation(
                &user_type_label(reset_type),
                tested_users.len(),
                users_to_reset.len(),
            ))
            .buttons(group_reset_confirm_buttons(reset_type))
            .await?;
        return stop_propagation();
    }

    if data == "group_reset_cancel" {
        state::set_step(ctx, user_id, "panel").await;
        edit_with_admin_panel(&event, tr("admin_wallets.group_reset_cancelled", &[])).await?;
        return stop_propagation();
    }

    if data.starts_with("group_reset_confirm:") {
        if parts.len() != 2 {
            event.answer_alert(tr("admin_wallets.bad_request", &[])).await?;
            return stop_propagation();
        }
        let reset_type = parts[1];
        let Some((tested_users, users_to_reset)) = reset_targets(&event, reset_type).await? else {
            return stop_propagation();
        };
        let user_type_text = user_type_label(reset_type);
        event
            .edit(texts::group_reset_processing(
                &user_type_text,
                tested_users.len(),
                users_to_reset.len(),
            ))
            .await?;

        let ids: Vec<i64> = users_to_reset.iter().map(|user| user.id).collect();
        let success_count = match user_repo::release_trials(db, &ids).await {
            Ok(count) => usize::try_from(count).unwrap_or(ids.len()).min(ids.len()),
            Err(err) => {
                tracing::error!(
                    "Group test reset of {} users failed, nothing was reset: {err}",
                    ids.len()
                );
                0
            }
        };
        let summary = ResetSummary {
            user_type_text: &user_type_text,
            tested_count: tested_users.len(),
            reset_count: users_to_reset.len(),
            success_count,
            failed_count: users_to_reset.len() - success_count,
        };
        edit_with_admin_panel(&event, texts::group_reset_result(&summary)).await?;
        ctx.enqueue_log_markdown(
            log_type::OTHER,
            texts::group_reset_log_message(user_id, texts::users_log_key(reset_type), &summary),
        )
        .await;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    stop_propagation()
}
