use grammers_tl_types as tl;
use pgb_core::i18n::{fa, fa_with};
use pgb_domain::models::enums::TransactionStatus;
use pgb_domain::models::{Settings, Transaction};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::manual_auto_approve_rules::is_webapp_receipt_log;
use pgb_domain::repo::transactions::{self, ManualApproval};
use pgb_domain::repo::{settings as settings_repo, user as user_repo};
use pgb_telegram::{ParseMode, TextMessage};

use super::manual_card_log::{ManualCardCaption, build_manual_card_log_caption};
use super::support::{inline_row, log_followup_failure, py_str, send_text, setting};
use crate::Ctx;
use crate::LogText;
use crate::billing::direct_pay::{self, bot_text};

pub fn format_named(template: &str, fields: &[(&str, String)]) -> anyhow::Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(c) => name.push(c),
                        None => anyhow::bail!("Single '{{' encountered in format string"),
                    }
                }
                let value = fields
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value)
                    .ok_or_else(|| anyhow::anyhow!("KeyError: {name:?}"))?;
                out.push_str(value);
            }
            '}' => anyhow::bail!("Single '}}' encountered in format string"),
            other => out.push(other),
        }
    }
    Ok(out)
}

pub async fn message_text(ctx: &Ctx, chat: i64, message_id: i64) -> Option<String> {
    let id = i32::try_from(message_id).ok()?;
    let ids = vec![tl::enums::InputMessage::Id(tl::types::InputMessageId { id })];
    let peer = ctx.tg.resolve_peer(chat).await.ok()?;
    let result = match peer {
        tl::enums::InputPeer::Channel(channel) => ctx
            .tg
            .invoke(tl::functions::channels::GetMessages {
                channel: tl::enums::InputChannel::Channel(tl::types::InputChannel {
                    channel_id: channel.channel_id,
                    access_hash: channel.access_hash,
                }),
                id: ids,
            })
            .await
            .ok()?,
        _ => ctx
            .tg
            .invoke(tl::functions::messages::GetMessages { id: ids })
            .await
            .ok()?,
    };
    let messages = match result {
        tl::enums::messages::Messages::Messages(m) => m.messages,
        tl::enums::messages::Messages::Slice(m) => m.messages,
        tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
        tl::enums::messages::Messages::NotModified(_) => return None,
    };
    messages.into_iter().find_map(|message| match message {
        tl::enums::Message::Message(m) => Some(m.message),
        _ => None,
    })
}

pub async fn auto_confirm(ctx: &Ctx) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let Some(settings) = settings_repo::get_settings(db).await else {
        return Ok(());
    };
    if !settings.flag("manual_auto_confirm") {
        return Ok(());
    }
    let now = pgb_core::time::now_secs();
    for tx in transactions::get_pending_manual_due_auto_approve(db, now).await? {
        if tx.status != TransactionStatus::Pending {
            continue;
        }
        let approval = transactions::approve_manual(
            db,
            &tx,
            settings.flag("manual_bonus_enabled"),
            settings.get_i64("manual_bonus_percent").unwrap_or(0),
        );
        let result = match approval.await {
            Ok(Some(result)) => result,
            Ok(None) => continue,
            Err(err) => {
                // Fail closed: nothing was credited; the receipt stays pending and scheduled.
                tracing::warn!("Manual card auto-approve of tx {} skipped this run: {err}", tx.id);
                continue;
            }
        };
        let followup = async {
            if !direct_pay::try_fulfill_after_manual_credit(ctx, tx.id, tx.user_id).await? {
                notify_user(ctx, &settings, &tx, &result).await?;
            }
            update_log_message(ctx, &settings, &tx, &result).await
        };
        if let Err(err) = followup.await {
            log_followup_failure(
                &err,
                &format!(
                    "Manual card tx {} credited (user={} amount={}) but notify/log failed",
                    tx.id, tx.user_id, tx.amount
                ),
            );
        }
    }
    Ok(())
}

fn non_empty(value: Option<&String>) -> Option<&str> {
    value.filter(|v| !v.is_empty()).map(String::as_str)
}

async fn notify_user(
    ctx: &Ctx,
    settings: &Settings,
    tx: &Transaction,
    result: &ManualApproval,
) -> anyhow::Result<()> {
    let bonus_percent = py_str(&setting(settings, "manual_bonus_percent"));
    let bonus_line = if result.bonus > 0 {
        fa_with(
            "admin_payment.approved_bonus_line",
            &[
                ("bonus", &fmt_int_commas(result.bonus)),
                ("percent", &bonus_percent),
                ("total", &fmt_int_commas(result.total)),
            ],
        )
    } else {
        String::new()
    };
    let template = bot_text(ctx, tx.user_id, "manual_card_approved_message").await;
    let message = format_named(
        &template,
        &[
            ("user_id", tx.user_id.to_string()),
            ("amount", fmt_int_commas(tx.amount)),
            ("bonus_line", bonus_line),
        ],
    )?;
    send_text(
        ctx,
        tx.user_id,
        &message,
        ParseMode::CustomMarkdown,
        Some(inline_row(fa_with(
            "admin_payment.user_new_balance_button",
            &[("balance", &fmt_int_commas(result.new_balance))],
        ))),
    )
    .await?;
    Ok(())
}

async fn update_log_message(
    ctx: &Ctx,
    settings: &Settings,
    tx: &Transaction,
    result: &ManualApproval,
) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let (Some(message_id), Some(chat_id)) = (
        tx.message_id.filter(|id| *id != 0),
        tx.message_chat_id.filter(|id| *id != 0),
    ) else {
        return Ok(());
    };
    let reduser = user_repo::read_user(db, tx.user_id).await?;
    let current = message_text(ctx, chat_id, message_id).await;
    let telegram_user = ctx.tg.get_user(tx.user_id).await.ok();
    let caption = ManualCardCaption {
        user_id: tx.user_id,
        amount: tx.amount,
        header: LogText::t("admin_logs.manual_card_auto_approved", &[]),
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
        new_balance: Some(result.new_balance),
        bonus: result.bonus,
        total: Some(result.total),
        bonus_percent: settings.get_i64("manual_bonus_percent").unwrap_or(0),
        created_at: Some(tx.created_at),
        completed_at: Some(result.completed_at),
        from_webapp: is_webapp_receipt_log(current.as_deref()),
    };
    let log_text = build_manual_card_log_caption(db, &caption).await?;
    let mut edit = TextMessage::new(ctx.render_log_caption(log_text).await, ParseMode::CustomMarkdown);
    edit.buttons =
        pgb_telegram::buttons::from_buttons(&inline_row(fa("receipt_review.auto_approved_button")))?;
    let message_id = i32::try_from(message_id)?;
    ctx.tg.edit_message(chat_id, message_id, &edit).await?;
    Ok(())
}
