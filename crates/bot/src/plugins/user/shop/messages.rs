use crate::keyboards::registry::is_menu_button;
use crate::keyboards::registry::static_text;
use pgb_core::i18n::tr;

use pgb_core::i18n::current_language;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{discount_codes, panels as panels_repo, settings as settings_repo};
use pgb_services::billing::direct_pay_flow;
use pgb_services::billing::user_state::{
    clear_user, get_data, get_data_many, get_step, set_data_many, set_step,
};
use pgb_services::panels::custom_buy::{
    CUSTOM_PLAN_ID, format_gb_value, panel_custom_buy_enabled, panel_custom_buy_settings,
    validate_custom_days, validate_custom_gb,
};
use pgb_services::webapp::usernames::{panel_user_exists, username_lookup_failed_message};
use serde_json::Value;

use crate::framework::{
    AnyEvent, EventCommon, HandlerResult, MessageEvent, MessageFilter, SentMessage, stop_propagation,
};
use crate::keyboards::buy::{build_buy_confirm_button_rows, buy_back_button, buy_cancel_button};
use crate::keyboards::common::is_keyboard_config_step;
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::{InlineButton, InlineRows};
use crate::middlewares::channel_join::extract_start_param;
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::user_lang;
use crate::shared::utils::media::Respond;
use crate::shared::utils::username::is_valid_username;

use super::helpers::{
    Source, bot_text, build_buy_panel_rows, buy_intro_text, buy_plan_locations, buy_username_context,
    confirm_buy_username, fill_locations, format_bot_text, show_buy_vpn_plans, value_f64, value_i64,
    value_str,
};
use super::states;

fn msg_source(event: &MessageEvent) -> Source {
    Source::Message(event.clone())
}

async fn retry_buttons(event: &MessageEvent) -> InlineRows {
    let ctx = event.ctx();
    vec![
        vec![crate::keyboards::buy::buy_default_username_button(ctx).await],
        vec![buy_cancel_button(ctx, "DataCancel").await],
    ]
}

pub async fn buy_service_handler<E>(event: E) -> HandlerResult
where
    E: Respond + EventCommon + Clone + Into<Source>,
{
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let lang = user_lang(ctx, user_id).await;
    let source: Source = event.clone().into();
    let setting = settings_repo::get_settings(db).await;
    if setting.as_ref().is_some_and(|s| !s.flag("sale_mode")) {
        if source.is_callback() {
            source.answer(&tr("shop.sale_closed", &[]), true).await;
        } else {
            let markup = bhome_buttons(ctx, user_id).await?;
            source.respond(&tr("shop.sale_closed", &[]), markup, true).await?;
        }
        return stop_propagation();
    }

    let panels = panels_repo::get_available_panels(db).await.unwrap_or_default();
    if !source.is_callback() {
        let removal = event
            .respond_with("⏳")
            .buttons(pgb_telegram::markup::clear_keyboard(false))
            .send()
            .await?;
        let _ = removal.delete().await;
    }

    let single_panel = setting.as_ref().is_some_and(|s| s.flag("single_panel_buy_mode")) && panels.len() == 1;
    if single_panel {
        set_step(ctx, user_id, "selectService").await;
        show_buy_vpn_plans(&source, &panels[0], lang, "DataCancel").await?;
        return stop_propagation();
    }

    let rows = build_buy_panel_rows(ctx, &panels).await;
    set_step(ctx, user_id, "selectService").await;
    let intro = buy_intro_text(ctx, lang).await;
    source.show(&intro, rows, true).await?;
    stop_propagation()
}

async fn buy_username_message_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let username = event.raw_text().trim().to_string();
    let (panel, _gig, _plan) = buy_username_context(ctx, event.sender_id()).await;
    if !is_valid_username(&username) {
        event
            .respond(static_text("shop.invalid_username"))
            .buttons(retry_buttons(&event).await)
            .send()
            .await?;
        return stop_propagation();
    }
    let taken = match panel.as_ref() {
        Some(panel) => panel_user_exists(panel, &username).await.map_err(|_| ()),
        None => Err(()),
    };
    match taken {
        Err(()) => {
            event
                .respond(username_lookup_failed_message())
                .buttons(retry_buttons(&event).await)
                .send()
                .await?;
            return stop_propagation();
        }
        Ok(true) => {
            event
                .respond(static_text("shop.username_in_use"))
                .buttons(retry_buttons(&event).await)
                .send()
                .await?;
            return stop_propagation();
        }
        Ok(false) => {}
    }
    confirm_buy_username(&msg_source(&event), &username, false).await?;
    stop_propagation()
}

async fn buy_discount_code_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let msg = event.raw_text().to_string();
    let lang = user_lang(ctx, user_id).await;
    let validation = discount_codes::validate_discount_code(db, &msg, Some(user_id)).await;
    delete_stored_message(&event, "msgid_Buy").await;

    let res = match validation {
        Ok(code) => code,
        Err(reason) => {
            let markup = bhome_buttons(ctx, user_id).await?;
            event.respond(reason).buttons(markup).send().await?;
            clear_user(ctx, user_id).await;
            set_step(ctx, user_id, crate::plugins::user::balance::STEP_HOME).await;
            return stop_propagation();
        }
    };

    let panel_code = get_data(ctx, user_id, "panel").await;
    let panel = match value_i64(&panel_code) {
        Some(code) => panels_repo::get_panel_by_code(db, code).await.ok().flatten(),
        None => None,
    };
    let (_, _, plan) = buy_username_context(ctx, user_id).await;
    let (Some(panel), Some(plan)) = (panel, plan) else {
        return reject_missing_session(&event, user_id, lang).await;
    };
    let new_amount = (plan.price - plan.price * (res.discount_percentage as f64 / 100.0)) as i64;

    let username = get_data(ctx, user_id, "username").await;
    let gig = value_f64(&get_data(ctx, user_id, "gig").await).unwrap_or(0.0);
    let locations = buy_plan_locations(ctx, &panel, &plan).await;
    let ip_limit_text = pgb_domain::format::format_ip_limit(Some(plan.ip_limit));
    let volume_text = pgb_domain::format::conversions::convert_storage(
        pgb_domain::format::PyNum::Float(gig),
        Some(&plan.plan_type),
        Some(&plan.data_limit_reset_strategy),
        false,
    );
    let template = bot_text(ctx, "config_purchase_discount_confirm", current_language()).await;
    let confirm_text = fill_locations(&template, locations.as_ref())
        .replace("{volume}", &volume_text)
        .replace("{duration}", &plan.duration.to_string())
        .replace("{config_name}", &value_str(&username))
        .replace("{config_type}", &panel.name)
        .replace("{user_limit}", &ip_limit_text)
        .replace("{original_price}", &fmt_int_commas(plan.price as i64))
        .replace("{new_price}", &fmt_int_commas(new_amount));

    let shortfall = direct_pay_flow::invoice_shortfall_notice(ctx, user_id, new_amount, false).await;
    let confirm_text = match shortfall.as_deref() {
        Some(notice) => format!("{confirm_text}\n\n{notice}"),
        None => confirm_text,
    };
    let mut confirm_buttons: InlineRows = vec![vec![InlineButton::inline(
        static_text("services.discount_applied"),
        "none",
    )]];
    confirm_buttons.extend(
        build_buy_confirm_button_rows(
            ctx,
            "Confirm_buy",
            "DataCancel",
            states::DISCOUNT_DATA,
            false,
            shortfall.is_some(),
        )
        .await,
    );
    event
        .respond(&confirm_text)
        .link_preview(false)
        .buttons(confirm_buttons)
        .send()
        .await?;
    set_data_many(
        ctx,
        user_id,
        &[
            ("codetakhfif", Value::from(res.code.clone())),
            ("codetakhfif_newprice", Value::from(new_amount)),
        ],
        None,
    )
    .await;
    set_step(ctx, user_id, "Takhfif_confirm_purchase").await;
    stop_propagation()
}

async fn custom_buy_reply(
    event: &MessageEvent,
    msgid: Option<i64>,
    text: &str,
    rows: InlineRows,
) -> HandlerResult {
    let ctx = event.ctx();
    let _ = event.delete().await;
    if let Some(id) = msgid.and_then(|id| i32::try_from(id).ok())
        && SentMessage::new(ctx.tg.clone(), event.chat_id(), Some(id))
            .edit(text)
            .buttons(rows.clone())
            .send()
            .await
            .is_ok()
    {
        return Ok(());
    }
    event.respond(text).buttons(rows).send().await?;
    Ok(())
}

async fn custom_buy_input_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let step = get_step(ctx, user_id).await.unwrap_or_default();
    let msg = event.raw_text().trim().to_string();
    let session = get_data_many(ctx, user_id, &["panel", "msgid_Buy", "gig"]).await;
    let msgid = session.get("msgid_Buy").and_then(value_i64);
    let panel = match session.get("panel").and_then(value_i64) {
        Some(code) => panels_repo::get_panel_by_code(&ctx.app.db, code)
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let Some(panel) = panel.filter(panel_custom_buy_enabled) else {
        event.respond(static_text("shop.custom_disabled")).send().await?;
        clear_user(ctx, user_id).await;
        set_step(ctx, user_id, "home").await;
        return stop_propagation();
    };
    let settings = panel_custom_buy_settings(&panel);
    let lang = user_lang(ctx, user_id).await;
    let back_rows: InlineRows = vec![
        vec![buy_back_button(ctx, format!("BuyVPN_{}", panel.code)).await],
        vec![buy_cancel_button(ctx, "DataCancel").await],
    ];

    if step == "custom_buy_enter_gb" {
        let value = match validate_custom_gb(&settings, &msg) {
            Ok(value) => value,
            Err(error) => {
                custom_buy_reply(&event, msgid, &error, back_rows).await?;
                return stop_propagation();
            }
        };
        set_data_many(
            ctx,
            user_id,
            &[
                ("gig", Value::from(value)),
                ("selected_plan_id", Value::from(CUSTOM_PLAN_ID)),
            ],
            None,
        )
        .await;
        set_step(ctx, user_id, "custom_buy_enter_days").await;
        let days_prompt = format_bot_text(
            ctx,
            "custom_buy_enter_days_message",
            lang,
            &[
                ("gb", format_gb_value(value)),
                ("min_days", settings.min_days.to_string()),
                ("max_days", settings.max_days.to_string()),
            ],
        )
        .await;
        custom_buy_reply(&event, msgid, &days_prompt, back_rows).await?;
        return stop_propagation();
    }

    if step == "custom_buy_enter_days" {
        let days = match validate_custom_days(&settings, &msg) {
            Ok(days) => days,
            Err(error) => {
                custom_buy_reply(&event, msgid, &error, back_rows).await?;
                return stop_propagation();
            }
        };
        let Some(gig) = session.get("gig").and_then(value_f64) else {
            set_step(ctx, user_id, "custom_buy_enter_gb").await;
            custom_buy_reply(&event, msgid, static_text("shop.volume_first"), back_rows).await?;
            return stop_propagation();
        };
        let price = settings.price(gig, days);
        set_data_many(
            ctx,
            user_id,
            &[
                ("custom_days", Value::from(days)),
                ("custom_price", Value::from(price)),
                ("custom_ip_limit", Value::from(settings.ip_limit)),
                ("selected_plan_id", Value::from(CUSTOM_PLAN_ID)),
            ],
            None,
        )
        .await;
        set_step(ctx, user_id, "enter_username").await;
        let username_message = bot_text(ctx, "enter_username_message", lang).await;
        let text = tr(
            "shop.custom_summary",
            &[
                ("volume", &format_gb_value(gig)),
                ("days", &days),
                ("price", &fmt_int_commas(price)),
                ("prompt", &username_message),
            ],
        );
        let rows: InlineRows = vec![
            vec![crate::keyboards::buy::buy_default_username_button(ctx).await],
            vec![buy_cancel_button(ctx, "DataCancel").await],
        ];
        custom_buy_reply(&event, msgid, &text, rows).await?;
    }
    stop_propagation()
}

async fn custom_buy_input_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let text = message_text(&event);
    if text.trim().is_empty() || text.trim().starts_with('/') {
        return false;
    }
    matches!(
        get_step(event.ctx(), event.sender_id()).await.as_deref(),
        Some("custom_buy_enter_gb" | "custom_buy_enter_days")
    )
}

async fn reject_missing_session(event: &MessageEvent, user_id: i64, lang: &str) -> HandlerResult {
    let ctx = event.ctx();
    let _ = lang;
    let markup = bhome_buttons(ctx, user_id).await?;
    event
        .respond(static_text("services.details_missing"))
        .buttons(markup)
        .send()
        .await?;
    clear_user(ctx, user_id).await;
    set_step(ctx, user_id, crate::plugins::user::balance::STEP_HOME).await;
    stop_propagation()
}

async fn delete_stored_message(event: &MessageEvent, key: &str) {
    let ctx = event.ctx();
    let value = get_data(ctx, event.sender_id(), key).await;
    if let Some(id) = value_i64(&value).and_then(|id| i32::try_from(id).ok()) {
        let _ = ctx.tg.delete_messages(event.chat_id(), &[id], true).await;
    }
}

fn message_text(event: &MessageEvent) -> String {
    event.raw_text().trim().to_string()
}

async fn buy_service_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let ctx = event.ctx();
    let step = get_step(ctx, event.sender_id()).await;
    if step.as_deref() == Some("ban") || is_keyboard_config_step(step.as_deref()) {
        return false;
    }
    let msg = event.raw_text().to_string();
    if msg.is_empty() {
        return false;
    }
    if let Some(param) = extract_start_param(&AnyEvent::Message(event.clone()))
        && param.to_lowercase() == "buy"
    {
        return true;
    }
    if msg == "/buy" {
        return true;
    }
    is_menu_button(&ctx.app.db, "bt.menu_buy_service", &msg).await
}

pub async fn buy_username_message_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let text = message_text(&event);
    if text.is_empty() || text.starts_with('/') {
        return false;
    }
    get_step(event.ctx(), event.sender_id()).await.as_deref() == Some("enter_username")
}

pub async fn buy_discount_code_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let text = message_text(&event);
    if text.is_empty() || text.starts_with('/') {
        return false;
    }
    get_step(event.ctx(), event.sender_id()).await.as_deref() == Some("WhatingForCodeTakhfif")
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(buy_service_filter),
        bot_is_offline(buy_service_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(custom_buy_input_filter),
        bot_is_offline(custom_buy_input_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(buy_username_message_filter),
        bot_is_offline(buy_username_message_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(buy_discount_code_filter),
        bot_is_offline(buy_discount_code_handler),
    )?;
    Ok(())
}
