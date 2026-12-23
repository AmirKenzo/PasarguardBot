use pgb_domain::models::User;
use pgb_domain::models::enums::TransactionStatus;
use pgb_domain::repo::manual_auto_approve_rules as rules;
use pgb_domain::repo::{
    log_channels, receipt_hash, settings as settings_repo, transactions, user as user_repo,
};
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::billing::direct_pay as direct_pay_service;
use pgb_services::billing::user_state::{clear_user, get_data, set_step};
use pgb_services::payments::manual_card_log::format_status_line;
use pgb_services::payments::receipts::{
    LOG_MANUAL_CARD, duplicate_check_skipped_line, duplicate_receipt_header, register_receipt_hash,
    send_receipt_file, transaction_review_buttons,
};

use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::keyboards::home::bhome_buttons;
use crate::plugins::PluginContext;
use crate::plugins::user::balance::messages::{
    default_text, fill, group_digits, is_nav_command, is_truthy, step_matches, value_as_i64,
};
use crate::plugins::user::balance::states::*;
use crate::shared::utils::maintenance::bot_is_offline;

async fn receipt_photo_filter(event: MessageEvent) -> bool {
    if !step_matches(&event, STEP_MABLAGH_SHARJ).await {
        return false;
    }
    let msg = event.raw_text().to_string();
    msg.is_empty() || !is_nav_command(&msg)
}

async fn user_info_log(ctx: &Ctx, user_id: i64) -> LogText {
    let (first, last, username) = match ctx.tg.get_user(user_id).await {
        Ok(info) => (info.first_name, info.last_name, info.username),
        Err(_) => (None, None, None),
    };
    let mut log = LogText::t("admin_logs.receipt_user_link", &[("user_id", &user_id)]);
    let name: Vec<String> = [first, last]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    if !name.is_empty() {
        log.append(&LogText::t(
            "admin_logs.receipt_name",
            &[("name", &name.join(" "))],
        ));
    }
    if let Some(username) = username.filter(|value| !value.is_empty()) {
        log.append(&LogText::t(
            "admin_logs.receipt_username",
            &[("username", &username)],
        ));
    }
    log
}

async fn count_method(ctx: &Ctx, user_id: i64, method: &str, status: &str) -> anyhow::Result<String> {
    let count =
        transactions::count_user_transactions(&ctx.app.db, user_id, Some(status), Some(method)).await?;
    Ok(group_digits(count))
}

async fn append_counts(ctx: &Ctx, log: &mut LogText, user_id: i64) -> anyhow::Result<()> {
    for (key, method) in [
        ("admin_logs.receipt_manual_counts", "manual"),
        ("admin_logs.receipt_auto_counts", "auto"),
    ] {
        log.append(&LogText::t(
            key,
            &[
                ("approved", &count_method(ctx, user_id, method, "approved").await?),
                ("rejected", &count_method(ctx, user_id, method, "rejected").await?),
            ],
        ));
    }
    Ok(())
}

async fn append_user(ctx: &Ctx, log: &mut LogText, user_id: i64, user: Option<&User>, amount: i64) {
    log.append(&user_info_log(ctx, user_id).await);
    let number = user.and_then(|u| u.number.as_deref()).unwrap_or("None");
    let balance = user.and_then(|u| u.amount).unwrap_or(0);
    log.append(&LogText::t("admin_logs.receipt_phone", &[("phone", &number)]));
    log.append(&LogText::t(
        "admin_logs.receipt_balance",
        &[("balance", &group_digits(balance))],
    ));
    log.append(&LogText::t(
        "admin_logs.receipt_amount_entered",
        &[("amount", &group_digits(amount))],
    ));
}

async fn receipt_photo_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if event.photo().is_none() {
        let text = default_text(&ctx, "manual_card_receipt_photo_error").await;
        event.respond(text).send().await?;
        return stop_propagation();
    }
    let db = &ctx.app.db;
    let mablagh = value_as_i64(&get_data(&ctx, user_id, "mablagh").await).unwrap_or(0);

    let Some(target) =
        log_channels::resolve_send_target(db, LOG_MANUAL_CARD, ctx.app.config.log_channel).await?
    else {
        let text = default_text(&ctx, "manual_card_log_channel_missing").await;
        event
            .respond(text)
            .buttons(bhome_buttons(&ctx, user_id).await?)
            .send()
            .await?;
        set_step(&ctx, user_id, STEP_START).await;
        clear_user(&ctx, user_id).await;
        return stop_propagation();
    };

    let content = event.download_media().await?.unwrap_or_default();
    let (duplicate, phash) = register_receipt_hash(&ctx, &content, user_id).await;
    let confirmed = fill(
        &default_text(&ctx, "manual_card_receipt_confirmed").await,
        &[("amount", group_digits(mablagh))],
    );
    if duplicate {
        event
            .respond(confirmed)
            .buttons(bhome_buttons(&ctx, user_id).await?)
            .send()
            .await?;
        set_step(&ctx, user_id, STEP_START).await;
        clear_user(&ctx, user_id).await;

        let reduser = user_repo::read_user(db, user_id).await?;
        let mut log = duplicate_receipt_header();
        append_user(&ctx, &mut log, user_id, reduser.as_ref(), mablagh).await;
        append_counts(&ctx, &mut log, user_id).await?;
        log.append(&LogText::t("admin_logs.receipt_duplicate_status", &[]));
        send_receipt_file(&ctx, target, &content, None, log, None).await?;
        return stop_propagation();
    }

    event
        .respond(confirmed)
        .buttons(bhome_buttons(&ctx, user_id).await?)
        .send()
        .await?;
    let reduser = user_repo::read_user(db, user_id).await?;
    let mut tx = transactions::create(
        db,
        user_id,
        mablagh,
        "manual",
        TransactionStatus::Pending.as_str(),
        None,
        None,
    )
    .await?;
    if (is_truthy(&get_data(&ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await)
        || direct_pay_service::get_pending(&ctx, user_id).await.is_some())
        && let Err(err) = direct_pay_service::link_transaction(&ctx, user_id, tx.id).await
    {
        tracing::warn!("direct_pay link_transaction({user_id}): {err}");
    }
    let duplicate_check_skipped = phash.is_none();
    let settings = settings_repo::get_settings(db).await;
    let matched_rule = rules::schedule_for_transaction(
        db,
        &mut tx,
        settings.as_ref().map(|s| s.flag("manual_auto_confirm")),
        duplicate_check_skipped,
    )
    .await?;
    let tx = transactions::get(db, tx.id).await?.unwrap_or(tx);
    let approved =
        transactions::count_user_transactions(db, user_id, Some("approved"), Some("manual")).await?;
    let auto_status = format_status_line(matched_rule.as_ref(), tx.auto_approve_at, approved);

    let mut log = LogText::t("admin_logs.receipt_header", &[]);
    append_user(&ctx, &mut log, user_id, reduser.as_ref(), mablagh).await;
    log.push("\n", "\n");
    log.append(&auto_status);
    append_counts(&ctx, &mut log, user_id).await?;
    log.push("\n", "\n");
    if duplicate_check_skipped {
        log.append(&duplicate_check_skipped_line());
        log.push("\n", "\n");
    }
    let buttons = transaction_review_buttons(tx.id);
    if let Some(message_id) = send_receipt_file(&ctx, target, &content, None, log, Some(buttons)).await? {
        transactions::update(
            db,
            tx.id,
            vec![
                ("message_id", i64::from(message_id).into()),
                ("message_chat_id", target.0.into()),
            ],
        )
        .await?;
    }
    if let Some(phash) = &phash {
        receipt_hash::update_transaction_id(db, phash, tx.id).await?;
    }
    set_step(&ctx, user_id, STEP_START).await;
    clear_user(&ctx, user_id).await;
    stop_propagation()
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(receipt_photo_filter),
        bot_is_offline::<MessageEvent, _, _>(receipt_photo_handler),
    )?;
    Ok(())
}
