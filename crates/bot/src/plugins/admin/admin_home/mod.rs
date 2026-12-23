use pgb_core::i18n::{is_text, tr};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::keyboards::is_button_text;
use pgb_domain::repo::log_channels;
use pgb_services::Ctx;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder,
    stop_propagation,
};
use crate::keyboards::admin::{DOCS_URL, panel_admin_buttons};
use crate::keyboards::common::is_keyboard_config_step;
use crate::keyboards::markup::InlineButton;
use crate::plugins::PluginContext;
use crate::shared::url_presets;
use crate::state;

pub const ADD_PANEL_STEPS: [&str; 11] = [
    "addPanel_name",
    "AddPanel_type",
    "AddPanel_url",
    "AddPanel_auth_type",
    "AddPanel_username",
    "AddPanel_password",
    "AddPanel_api_key",
    "AddPanel_select_group",
    "ChangePanelAuth_username",
    "ChangePanelAuth_password",
    "ChangePanelAuth_api_key",
];

pub const PANEL_STEP: &str = "panel";

async fn logs_not_configured(ctx: &Ctx) -> bool {
    ctx.app.config.log_channel.is_none()
        && log_channels::get_all_log_channels(&ctx.app.db)
            .await
            .is_ok_and(|channels| !channels.iter().any(|channel| channel.is_active))
}

fn welcome_text(user_id: i64, username: &str) -> String {
    tr(
        "admin_home.welcome",
        &[("user_id", &user_id), ("username", &username)],
    )
}

pub async fn send_admin_home(ctx: &Ctx, user_id: i64, username: Option<&str>) -> HandlerResult {
    state::set_step(ctx, user_id, PANEL_STEP).await;
    let mut text = format!(
        "{}\n{}\n\n{}\n",
        welcome_text(user_id, username.filter(|name| !name.is_empty()).unwrap_or("—")),
        tr("admin_home.docs", &[("url", &DOCS_URL)]),
        tr("admin_home.free_notice", &[])
    );
    if logs_not_configured(ctx).await {
        text.push_str(&format!("\n{}\n", tr("admin_home.setup_warning", &[])));
    }
    SendBuilder::new(ctx.tg.clone(), user_id, text)
        .buttons(panel_admin_buttons(&ctx.app.config.webapp_url))
        .await?;
    Ok(())
}

pub async fn edit_to_admin_home(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    state::set_step(ctx, event.sender_id(), PANEL_STEP).await;
    let sender = event.get_sender().await.ok().flatten();
    let username = sender
        .and_then(|sender| sender.username)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| tr("admin_home.no_username", &[]));
    event
        .edit(welcome_text(event.sender_id(), &username))
        .buttons(panel_admin_buttons(&ctx.app.config.webapp_url))
        .await?;
    Ok(())
}

pub async fn get_bot_username(ctx: &Ctx) -> String {
    url_presets::get_bot_username(&ctx.tg).await
}

pub use url_presets::format_admin_links_message;

pub(crate) async fn callback_back_to_admin_panel(event: CallbackEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let _ = event.answer().await;
    let _ = event.delete().await;
    let user = event.get_sender().await.ok().flatten();
    let username = user.and_then(|user| user.username);
    send_admin_home(event.ctx(), event.sender_id(), username.as_deref()).await?;
    stop_propagation()
}

fn panel_command_filter(event: &MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || !event.is_private() {
        return false;
    }
    let msg = py_strip(event.text());
    msg == "/panel" || is_text("common.back_to_panel", msg)
}

async fn message_handler_admin_panel(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if state::get_step(ctx, user_id)
        .await
        .is_some_and(|step| ADD_PANEL_STEPS.contains(&step.as_str()))
    {
        state::clear_user(ctx, user_id).await;
    }
    let user = event.get_sender().await.ok().flatten();
    let username = user.and_then(|user| user.username);
    send_admin_home(ctx, user_id, username.as_deref()).await
}

async fn admin_menu_entry_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || !event.is_private() {
        return false;
    }
    let ctx = event.ctx();
    if is_keyboard_config_step(state::get_step(ctx, event.sender_id()).await.as_deref()) {
        return false;
    }
    let msg = py_strip(event.text());
    if is_text("admin_menu.ready_links", msg) {
        return true;
    }
    is_button_text(
        &ctx.app.db,
        "bt.menu_admin_panel",
        &tr("buttons.bt.menu_admin_panel", &[]),
        msg,
    )
    .await
}

async fn admin_menu_entry_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    if is_text("admin_menu.ready_links", py_strip(event.text())) {
        let bot_username = get_bot_username(ctx).await;
        let links_message = format_admin_links_message(&bot_username);
        let buttons = vec![vec![InlineButton::inline(
            tr("common.back_to_panel", &[]),
            "back_to_admin_panel",
        )]];
        event.respond(links_message).buttons(buttons).await?;
        return Ok(());
    }
    let user = event.get_sender().await.ok().flatten();
    let username = user.and_then(|user| user.username);
    send_admin_home(ctx, event.sender_id(), username.as_deref()).await
}

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_message(
        MessageFilter::new().incoming().func_sync(panel_command_filter),
        message_handler_admin_panel,
    )?;
    kenzo.on_message(
        MessageFilter::new().incoming().func(admin_menu_entry_filter),
        admin_menu_entry_handler,
    )?;
    kenzo.on_callback(
        CallbackFilter::new()
            .data("back_to_admin_panel")
            .func_sync(|event: &CallbackEvent| event.bot().is_admin(event.sender_id())),
        callback_back_to_admin_panel,
    )?;
    Ok(())
}
