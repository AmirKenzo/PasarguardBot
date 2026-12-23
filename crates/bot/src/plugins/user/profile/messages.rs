use crate::keyboards::registry::is_menu_button;
use pgb_core::i18n::is_text;
use pgb_core::i18n::tr;
use pgb_domain::models::User;
use pgb_domain::repo::{discount_codes, user as user_repo};
use pgb_services::Ctx;
use pgb_services::billing::sticky_discount::{format_profile_sticky_discount, get_sticky_discount};

use pgb_telegram::TelegramClient;

use crate::framework::{EventCommon, HandlerResult, MessageEvent};
use crate::keyboards::common::is_keyboard_config_step;
use crate::plugins::user::profile::states;
use crate::plugins::user::profile::texts;
use crate::state;
use pgb_domain::format::dates::{DateInput, time_date};

pub async fn profile_message_text(client: &TelegramClient, ctx: &Ctx, user_id: i64, info: &User) -> String {
    let date_label = match info.time_s.filter(|value| *value != 0) {
        Some(ts) => time_date(Some(DateInput::Timestamp(ts as f64)))
            .map(|date| date.jf)
            .unwrap_or_else(|_| tr("profile.date_missing", &[])),
        None => tr("profile.date_missing", &[]),
    };
    let discount_status = discount_status(client, ctx, user_id).await;
    texts::profile_message(user_id, info, &date_label, &discount_status)
}

async fn discount_status(client: &TelegramClient, ctx: &Ctx, user_id: i64) -> String {
    if let Some(sticky) = get_sticky_discount(ctx, user_id).await
        && sticky.is_public
    {
        let bot_username = bot_username(client).await;
        return format_profile_sticky_discount(&sticky, &bot_username);
    }
    match discount_codes::get_code_whith_user_id(&ctx.app.db, user_id).await {
        Some(discount) => texts::discount_code_text(&discount),
        None => tr("profile.no_discount", &[]),
    }
}

async fn bot_username(client: &TelegramClient) -> String {
    match client.get_me().await {
        Ok(me) => me
            .username
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "bott".to_string()),
        Err(_) => "bott".to_string(),
    }
}

pub async fn menu_profile_filter(event: MessageEvent) -> bool {
    if event.is_channel() {
        return false;
    }
    let step = state::get_step(event.ctx(), event.sender_id()).await;
    if is_keyboard_config_step(step.as_deref()) {
        return false;
    }
    let text = event.raw_text().to_string();
    if text == states::PROFILE_COMMAND || is_text("profile.menu_alias", &text) {
        return true;
    }
    is_menu_button(&event.ctx().app.db, "bt.menu_profile", &text).await
}

pub async fn menu_profile(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let Some(info) = user_repo::read_user(&ctx.app.db, user_id).await.ok().flatten() else {
        return Ok(());
    };
    let message = profile_message_text(event.client(), ctx, user_id, &info).await;
    event.respond(message).await?;
    crate::framework::stop_propagation()
}
