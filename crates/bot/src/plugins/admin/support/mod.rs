use pgb_core::i18n::tr;
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::user::{clear_user_status, set_user_status};
use pgb_services::Ctx;
use pgb_services::broadcast::tg;
use pgb_telegram::{ParseMode, TextMessage, TgError};
use serde_json::Value;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter,
};
use crate::keyboards::admin::home_back;
use crate::keyboards::markup::InlineButton;
use crate::plugins::PluginContext;
use crate::plugins::user::services::rich::edit_rich_message;
use crate::shared::support_ticket::{
    FILTER_ACTIVE, FILTER_ALL, ServicesListContext, SupportTicket, TARGET_GENERAL,
    build_admin_service_detail, build_admin_service_detail_rich, build_admin_services_list,
    build_ticket_view, load_service_card, mint_list_context, recall_list_context, recall_ticket,
    remember_list_context, remember_ticket, ticket_from_message,
};
use crate::state;

const REPLY_STEP: &str = "sendSupport";
const TARGET_KEY: &str = "idUserSupport";
const REPLY_PREFIX: &str = "sendm_";
const REFRESH_PREFIX: &str = "supref:";
const OTHER_SERVICES_PREFIX: &str = "supoth:";
const LIST_PREFIX: &str = "supl:";
const DETAIL_PREFIX: &str = "supd:";
const BACK_PREFIX: &str = "supb:";
const CANCEL_TEXTS: [&str; 3] = ["🏠", "/start", "/panel"];

struct BanAction {
    prefix: &'static str,
    ban: bool,
    edit: bool,
    next: &'static str,
}

const BAN_ACTIONS: [BanAction; 4] = [
    BanAction {
        prefix: "bansup_",
        ban: true,
        edit: false,
        next: "unbanunbansup",
    },
    BanAction {
        prefix: "unbansup_",
        ban: false,
        edit: false,
        next: "banbansup",
    },
    BanAction {
        prefix: "unbanunbansup_",
        ban: false,
        edit: true,
        next: "banbansup",
    },
    BanAction {
        prefix: "banbansup_",
        ban: true,
        edit: true,
        next: "unbansup",
    },
];

fn ban_action_of(data: &str) -> Option<(&'static BanAction, &str)> {
    BAN_ACTIONS
        .iter()
        .find_map(|action| Some((action, data.strip_prefix(action.prefix)?)))
}

fn support_callback_filter(event: &CallbackEvent) -> bool {
    let data = event.data_str();
    event.bot().is_admin(event.sender_id())
        && (ban_action_of(&data).is_some()
            || [
                REPLY_PREFIX,
                REFRESH_PREFIX,
                OTHER_SERVICES_PREFIX,
                LIST_PREFIX,
                DETAIL_PREFIX,
                BACK_PREFIX,
            ]
            .iter()
            .any(|prefix| data.starts_with(prefix)))
}

async fn change_ban(event: &CallbackEvent, action: &BanAction, target: i64) -> HandlerResult {
    let db = &event.ctx().app.db;
    if action.ban {
        event.answer_alert(tr("admin_support.banned_alert", &[])).await?;
        set_user_status(db, target, "ban", None, None).await?;
    } else {
        event
            .answer_alert(tr("admin_support.unbanned_alert", &[]))
            .await?;
        clear_user_status(db, target, None, None).await?;
    }
    let (done, toggle) = if action.ban {
        ("admin_support.user_banned", "admin_support.unban_button")
    } else {
        ("admin_support.user_unbanned", "admin_support.ban_button")
    };
    let text = tr(done, &[("target", &target)]);
    let buttons = vec![vec![
        InlineButton::inline(
            tr("admin_support.reply_button", &[]),
            format!("{REPLY_PREFIX}{target}"),
        ),
        InlineButton::inline(tr(toggle, &[]), format!("{}_{target}", action.next)),
    ]];
    if action.edit {
        event.edit(text).html().buttons(buttons).await?;
    } else {
        event.respond(text).html().buttons(buttons).await?;
    }
    Ok(())
}

async fn alert(event: &CallbackEvent, key: &str) -> HandlerResult {
    event.answer_alert(tr(key, &[])).await?;
    Ok(())
}

fn is_unchanged(err: &TgError) -> bool {
    err.rpc_name() == Some("MESSAGE_NOT_MODIFIED")
}

async fn stored_or_shown_ticket(
    event: &CallbackEvent,
    user_id: i64,
    target: &str,
    token: &str,
) -> Option<SupportTicket> {
    let cached = recall_ticket(event.ctx(), token)
        .await
        .filter(|ticket| ticket.user_id == user_id);
    let ticket = match cached {
        Some(ticket) => ticket,
        None => ticket_from_message(&event.get_message().await.ok().flatten()?, user_id, target)?,
    };
    (!ticket.text.is_empty()).then_some(ticket)
}

async fn refresh_ticket(event: &CallbackEvent, data: &str) -> HandlerResult {
    let mut parts = data.splitn(3, ':');
    let user_id = parts.next().and_then(|raw| raw.parse::<i64>().ok());
    let (Some(user_id), Some(target)) = (user_id, parts.next()) else {
        return alert(event, "support_ticket.invalid_request").await;
    };
    let token = parts.next().unwrap_or_default();
    let Some(ticket) = stored_or_shown_ticket(event, user_id, target, token).await else {
        return alert(event, "support_ticket.text_missing").await;
    };
    let ctx = event.ctx();
    let (text, buttons) = build_ticket_view(ctx, &ticket).await;
    let answer = match event.edit(text).html().link_preview(false).buttons(buttons).await {
        Ok(()) => "support_ticket.refreshed",
        Err(err) if is_unchanged(&err) => "support_ticket.up_to_date",
        Err(err) => {
            tracing::warn!("support refresh: edit failed for {user_id}: {err}");
            return alert(event, "support_ticket.edit_failed").await;
        }
    };
    remember_ticket(ctx, &ticket).await;
    event.answer_text(tr(answer, &[])).await?;
    Ok(())
}

async fn open_services_list(event: &CallbackEvent, data: &str) -> HandlerResult {
    let parts: Vec<&str> = data.split(':').collect();
    let (Some(Ok(user_id)), Some(target)) = (parts.first().map(|raw| raw.parse::<i64>()), parts.get(2))
    else {
        return alert(event, "support_ticket.invalid_request").await;
    };
    event.answer().await?;
    let ctx = event.ctx();
    let sender_name = recall_ticket(ctx, parts.get(3).copied().unwrap_or_default())
        .await
        .filter(|ticket| ticket.user_id == user_id)
        .map(|ticket| ticket.sender_name);
    let context = ServicesListContext {
        user_id,
        target: if target.is_empty() { TARGET_GENERAL } else { target }.to_string(),
        filter: FILTER_ALL.to_string(),
        page: 1,
        sender_name,
    };
    let token = mint_list_context();
    remember_list_context(ctx, &token, &context).await;
    let (text, buttons) = match build_admin_services_list(ctx, &token, &context).await {
        Ok(list) => list,
        Err(err) => {
            tracing::warn!("support list: build failed for {user_id}: {err}");
            event.respond(tr("support_ticket.list_failed", &[])).await?;
            return Ok(());
        }
    };
    event
        .respond(text)
        .html()
        .link_preview(false)
        .buttons(buttons)
        .await?;
    Ok(())
}

async fn edit_services_list(
    event: &CallbackEvent,
    token: &str,
    context: &ServicesListContext,
) -> HandlerResult {
    let (text, buttons) = build_admin_services_list(event.ctx(), token, context).await?;
    let edited = event
        .edit(text.clone())
        .html()
        .link_preview(false)
        .buttons(buttons.clone())
        .await;
    match edited {
        Ok(()) => return Ok(()),
        Err(err) if is_unchanged(&err) => return Ok(()),
        Err(err) => tracing::warn!("support list: edit failed for {}: {err}", context.user_id),
    }
    event
        .respond(text)
        .html()
        .link_preview(false)
        .buttons(buttons)
        .await?;
    Ok(())
}

async fn edit_services_page(event: &CallbackEvent, data: &str) -> HandlerResult {
    let parts: Vec<&str> = data.split(':').collect();
    let [token, filter @ (FILTER_ALL | FILTER_ACTIVE), page] = parts[..] else {
        return alert(event, "support_ticket.invalid_request").await;
    };
    let ctx = event.ctx();
    let Some(mut context) = recall_list_context(ctx, token).await else {
        return alert(event, "support_ticket.page_expired").await;
    };
    event.answer().await?;
    context.filter = filter.to_string();
    context.page = page.parse().unwrap_or(1);
    remember_list_context(ctx, token, &context).await;
    edit_services_list(event, token, &context).await
}

async fn open_service_detail(event: &CallbackEvent, data: &str) -> HandlerResult {
    let Some((token, Ok(code))) = data
        .split_once(':')
        .map(|(token, code)| (token, code.parse::<i64>()))
    else {
        return alert(event, "support_ticket.invalid_request").await;
    };
    let ctx = event.ctx();
    let Some(context) = recall_list_context(ctx, token).await else {
        return alert(event, "support_ticket.page_expired").await;
    };
    event.answer().await?;
    let card = load_service_card(ctx, context.user_id, &code.to_string()).await;
    let blocks = build_admin_service_detail_rich(token, code, &card);
    match edit_rich_message(ctx, event, blocks, None).await {
        Ok(()) => return Ok(()),
        Err(err) if err.downcast_ref::<TgError>().is_some_and(is_unchanged) => return Ok(()),
        Err(err) => tracing::warn!("support detail: rich edit failed, using the plain card: {err}"),
    }
    let (text, buttons) = build_admin_service_detail(token, code, card);
    event
        .edit(text)
        .html()
        .link_preview(false)
        .buttons(buttons)
        .await?;
    Ok(())
}

async fn back_to_services_list(event: &CallbackEvent, token: &str) -> HandlerResult {
    let Some(context) = recall_list_context(event.ctx(), token).await else {
        return alert(event, "support_ticket.page_expired").await;
    };
    event.answer().await?;
    edit_services_list(event, token, &context).await
}

async fn support_callback(event: CallbackEvent) -> HandlerResult {
    let data = event.data_str();
    if let Some(rest) = data.strip_prefix(REFRESH_PREFIX) {
        return refresh_ticket(&event, rest).await;
    }
    if let Some(rest) = data.strip_prefix(OTHER_SERVICES_PREFIX) {
        return open_services_list(&event, rest).await;
    }
    if let Some(rest) = data.strip_prefix(LIST_PREFIX) {
        return edit_services_page(&event, rest).await;
    }
    if let Some(rest) = data.strip_prefix(DETAIL_PREFIX) {
        return open_service_detail(&event, rest).await;
    }
    if let Some(token) = data.strip_prefix(BACK_PREFIX) {
        return back_to_services_list(&event, token).await;
    }
    if let Some((action, raw)) = ban_action_of(&data) {
        let target: i64 = raw.parse()?;
        if let Err(err) = change_ban(&event, action, target).await {
            event
                .answer_alert(tr("admin_support.ban_failed", &[("err", &err)]))
                .await?;
        }
    } else if let Some(user_id) = data.strip_prefix(REPLY_PREFIX) {
        event
            .respond(tr("admin_support.reply_prompt", &[("user_id", &user_id)]))
            .buttons(home_back())
            .await?;
        state::set_step(event.ctx(), event.sender_id(), REPLY_STEP).await;
        state::set_data(event.ctx(), event.sender_id(), TARGET_KEY, user_id).await;
    }
    Ok(())
}

async fn support_reply_filter(event: MessageEvent) -> bool {
    state::get_step(event.ctx(), event.sender_id()).await.as_deref() == Some(REPLY_STEP)
}

async fn end_reply(event: &MessageEvent, notice: &str) -> HandlerResult {
    state::delete_data(event.ctx(), event.sender_id(), TARGET_KEY).await;
    state::set_step(event.ctx(), event.sender_id(), "none").await;
    event.reply(notice).await?;
    Ok(())
}

async fn send_reply(ctx: &Ctx, event: &MessageEvent, recipient_id: i64) -> anyhow::Result<()> {
    let text = event.raw_text();
    match event.media().filter(|media| !tg::is_web_page(Some(media))) {
        Some(media) => {
            let input = tg::input_media(media)?;
            tg::send_media(&ctx.tg, recipient_id, input, text, None, None).await?;
        }
        None => {
            let message = TextMessage::new(text.to_string(), ParseMode::CustomMarkdown);
            ctx.tg.send_message(recipient_id, &message).await?;
        }
    }
    Ok(())
}

async fn support_reply(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let target = match state::get_data(ctx, event.sender_id(), TARGET_KEY).await {
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    };
    if target.is_empty() {
        event.reply(tr("admin_support.no_recipient", &[])).await?;
        state::set_step(ctx, event.sender_id(), "none").await;
        return Ok(());
    }
    if CANCEL_TEXTS.contains(&event.raw_text()) {
        return end_reply(&event, &tr("admin_support.reply_canceled", &[])).await;
    }
    let Ok(recipient_id) = py_strip(&target).parse::<i64>() else {
        return end_reply(&event, &tr("admin_support.invalid_user_id", &[])).await;
    };
    if event.media().is_none() && event.raw_text().is_empty() {
        event.reply(tr("admin_support.empty_message", &[])).await?;
        return Ok(());
    }
    let notice = match send_reply(ctx, &event, recipient_id).await {
        Ok(()) => tr("admin_support.sent", &[]),
        Err(err) => tr("admin_support.send_failed", &[("err", &err)]),
    };
    event.reply(notice).await?;
    Ok(())
}

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(support_reply_filter),
        support_reply,
    )?;
    kenzo.on_callback(
        CallbackFilter::new().func_sync(support_callback_filter),
        support_callback,
    )?;
    Ok(())
}
