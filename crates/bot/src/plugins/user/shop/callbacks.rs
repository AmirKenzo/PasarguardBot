use crate::keyboards::registry::static_text;
use pgb_core::i18n::tr;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{
    discount_codes, panels as panels_repo, plans as plans_repo, settings as settings_repo,
};
use pgb_services::billing::sticky_discount::{discounted_price, get_sticky_discount};
use pgb_services::billing::user_state::{get_data, get_step, set_data, set_data_many, set_step};
use pgb_services::panels::custom_buy::{
    CUSTOM_PLAN_ID, format_gb_value, panel_custom_buy_enabled, panel_custom_buy_settings,
};
use serde_json::Value;

use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::keyboards::buy::{build_buy_username_prompt_rows, buy_back_button, buy_cancel_button};
use crate::keyboards::home::bhome_buttons;
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::user_lang;
use crate::shared::guards::callback_guards::notify_session_expired;
use crate::shared::utils::username::generate_unique_username;

use super::helpers::{
    Source, bot_text, buy_username_context, clear_custom_buy_session, complete_vpn_purchase,
    confirm_buy_username, format_bot_text, generate_volume_buttons, load_purchase_context,
    resolve_buy_plan_from_session, show_buy_service_selection, show_buy_username_prompt, show_buy_vpn_plans,
    value_f64, value_i64, value_str,
};

fn data_text(event: &CallbackEvent) -> String {
    event.data_str()
}

fn split_int(data: &str, index: usize) -> Option<i64> {
    data.split('_').nth(index).and_then(|part| part.parse().ok())
}

async fn expired_or_return(source: &Source) -> HandlerResult {
    if let Source::Callback(event) = source {
        notify_session_expired(event).await?;
    }
    Ok(())
}

async fn back_to_panels_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let setting = settings_repo::get_settings(&event.ctx().app.db).await;
    if setting.as_ref().is_some_and(|s| !s.flag("sale_mode")) {
        source.answer(&tr("shop.sale_closed", &[]), true).await;
        return stop_propagation();
    }
    let lang = user_lang(event.ctx(), event.sender_id()).await;
    show_buy_service_selection(&source, lang).await?;
    stop_propagation()
}

async fn buy_vpn_panel_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let ctx = event.ctx();
    let selected_code = data_text(&event).replacen("BuyVPN_", "", 1);
    let panel = match selected_code.parse::<i64>() {
        Ok(code) => panels_repo::get_panel_by_code(&ctx.app.db, code)
            .await
            .ok()
            .flatten(),
        Err(_) => None,
    };
    let Some(panel) = panel else {
        source.answer(&tr("shop.panel_not_found", &[]), true).await;
        return stop_propagation();
    };
    let lang = user_lang(ctx, event.sender_id()).await;
    show_buy_vpn_plans(&source, &panel, lang, "backtopanels").await?;
    stop_propagation()
}

async fn select_duration_group_for_buy_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let ctx = event.ctx();
    let data = data_text(&event);
    let parts: Vec<&str> = data.split(':').collect();
    let panel_code = parts
        .get(1)
        .and_then(|part| part.parse::<i64>().ok())
        .unwrap_or(0);
    let duration = parts
        .get(2)
        .and_then(|part| part.parse::<i64>().ok())
        .unwrap_or(0);

    let Some(panel) = panels_repo::get_panel_by_code(&ctx.app.db, panel_code)
        .await
        .ok()
        .flatten()
    else {
        source.answer(&tr("shop.panel_not_found", &[]), true).await;
        return stop_propagation();
    };
    let lang = user_lang(ctx, event.sender_id()).await;
    let panel_volume_text = bot_text(ctx, "buy_select_panel_volume_message", lang).await;
    let formatted = panel_volume_text.replace("{panel_name}", &panel.name);
    let buttons = generate_volume_buttons(ctx, panel_code, None, Some(&[duration]), "backtopanels").await;
    source.show(&formatted, buttons, true).await?;
    set_data(ctx, event.sender_id(), "panel", Value::from(panel_code)).await;
    set_step(ctx, event.sender_id(), "selectData").await;
    stop_propagation()
}

async fn select_plan_for_buy_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if get_step(ctx, user_id).await.as_deref() != Some("selectData") {
        notify_session_expired(&event).await?;
        return Ok(());
    }

    let data = data_text(&event);
    let plan_id = split_int(&data, 1).unwrap_or(0);
    let panel_code = value_i64(&get_data(ctx, user_id, "panel").await);
    let plan = plans_repo::get_plan(&ctx.app.db, plan_id)
        .await
        .filter(|plan| Some(plan.panel_code) == panel_code);
    let Some(plan) = plan else {
        source.answer(static_text("services.plan_not_found"), true).await;
        return stop_propagation();
    };

    clear_custom_buy_session(ctx, user_id).await;
    set_data(ctx, user_id, "gig", Value::from(plan.storage)).await;
    set_data(ctx, user_id, "selected_plan_id", Value::from(plan_id)).await;

    set_step(ctx, user_id, "enter_username").await;
    let lang = user_lang(ctx, user_id).await;
    let username_message = bot_text(ctx, "enter_username_message", lang).await;
    let markup = build_buy_username_prompt_rows(ctx).await;
    source.show(&username_message, markup, true).await?;
    stop_propagation()
}

async fn custom_buy_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let data = data_text(&event);
    let panel_code = data
        .strip_prefix("CustomBuy_")
        .and_then(|code| code.parse::<i64>().ok());
    let panel = match panel_code {
        Some(code) => panels_repo::get_panel_by_code(&ctx.app.db, code)
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let Some(panel) = panel.filter(panel_custom_buy_enabled) else {
        source.answer(static_text("shop.custom_disabled"), true).await;
        return stop_propagation();
    };
    let settings = panel_custom_buy_settings(&panel);

    clear_custom_buy_session(ctx, user_id).await;
    set_data_many(
        ctx,
        user_id,
        &[
            ("panel", Value::from(panel.code)),
            ("selected_plan_id", Value::from(CUSTOM_PLAN_ID)),
        ],
        None,
    )
    .await;
    set_step(ctx, user_id, "custom_buy_enter_gb").await;
    let lang = user_lang(ctx, user_id).await;
    let gb_prompt = format_bot_text(
        ctx,
        "custom_buy_enter_gb_message",
        lang,
        &[
            ("panel_name", panel.name.clone()),
            ("price_per_gb", fmt_int_commas(settings.price_per_gb)),
            ("price_per_day", fmt_int_commas(settings.price_per_day)),
            ("min_gb", format_gb_value(settings.min_gb)),
            ("max_gb", format_gb_value(settings.max_gb)),
        ],
    )
    .await;
    let markup = vec![
        vec![buy_back_button(ctx, format!("BuyVPN_{}", panel.code)).await],
        vec![buy_cancel_button(ctx, "DataCancel").await],
    ];
    source.show(&gb_prompt, markup, true).await?;
    set_data(
        ctx,
        user_id,
        "msgid_Buy",
        Value::from(i64::from(event.message_id())),
    )
    .await;
    stop_propagation()
}

async fn retry_buy_username_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    if pgb_services::billing::user_state::get_step(event.ctx(), event.sender_id())
        .await
        .as_deref()
        != Some("enter_username")
    {
        return expired_or_return(&source).await;
    }
    show_buy_username_prompt(&source).await?;
    stop_propagation()
}

async fn generate_buy_username_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if pgb_services::billing::user_state::get_step(ctx, user_id)
        .await
        .as_deref()
        != Some("enter_username")
    {
        return expired_or_return(&source).await;
    }
    let (panel, _gig, _plan) = buy_username_context(ctx, user_id).await;
    let generated = match panel.as_ref() {
        Some(panel) => generate_unique_username(panel).await.ok(),
        None => None,
    };
    let Some(username) = generated else {
        source
            .answer(
                pgb_services::webapp::usernames::username_lookup_failed_message(),
                true,
            )
            .await;
        return stop_propagation();
    };
    confirm_buy_username(&source, &username, true).await?;
    stop_propagation()
}

async fn apply_buy_discount_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if pgb_services::billing::user_state::get_step(ctx, user_id)
        .await
        .as_deref()
        != Some("crconf")
    {
        return expired_or_return(&source).await;
    }
    let text = static_text("services.ask_discount");
    event
        .edit(text)
        .link_preview(false)
        .buttons(vec![vec![buy_cancel_button(ctx, "DataCancel").await]])
        .send()
        .await?;
    set_data(ctx, user_id, "msgid_Buy", Value::from(event.message_id())).await;
    set_step(ctx, user_id, "WhatingForCodeTakhfif").await;
    stop_propagation()
}

async fn confirm_discounted_buy_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if pgb_services::billing::user_state::get_step(ctx, user_id)
        .await
        .as_deref()
        != Some("Takhfif_confirm_purchase")
    {
        return expired_or_return(&source).await;
    }
    let plan = resolve_buy_plan_from_session(ctx, user_id).await;
    let new_price = get_data(ctx, user_id, "codetakhfif_newprice").await;
    let code_takhfif = get_data(ctx, user_id, "codetakhfif").await;
    let (Some(plan), false, false) = (plan, new_price.is_null(), code_takhfif.is_null()) else {
        let markup = bhome_buttons(ctx, user_id).await?;
        source
            .show(static_text("services.details_missing"), markup, true)
            .await?;
        return stop_propagation();
    };
    let new_price = value_f64(&new_price)
        .map(|value| value as i64)
        .unwrap_or(plan.price as i64);
    let code = value_str(&code_takhfif);
    if discount_codes::validate_discount_code(&ctx.app.db, &code, Some(user_id))
        .await
        .is_err()
    {
        let markup = bhome_buttons(ctx, user_id).await?;
        source
            .show(static_text("shop.discount_invalid"), markup, true)
            .await?;
        return stop_propagation();
    }
    complete_vpn_purchase(&source, new_price, Some(&code)).await?;
    stop_propagation()
}

async fn confirm_buy_callback(event: CallbackEvent) -> HandlerResult {
    let source = Source::Callback(event.clone());
    let ctx = event.ctx();
    let user_id = event.sender_id();
    if pgb_services::billing::user_state::get_step(ctx, user_id)
        .await
        .as_deref()
        != Some("crconf")
    {
        return expired_or_return(&source).await;
    }
    let (_gig, _panel_code, plan) = load_purchase_context(ctx, user_id).await;
    let Some(plan) = plan else {
        let markup = bhome_buttons(ctx, user_id).await?;
        source
            .show(static_text("services.details_missing"), markup, true)
            .await?;
        return stop_propagation();
    };
    match get_sticky_discount(ctx, user_id).await {
        Some(sticky) => {
            let new_price = discounted_price(plan.price, sticky.discount_percentage);
            complete_vpn_purchase(&source, new_price, Some(&sticky.code)).await?;
        }
        None => {
            complete_vpn_purchase(&source, plan.price as i64, None).await?;
        }
    }
    stop_propagation()
}

fn exact(data: &str) -> CallbackFilter {
    CallbackFilter::new().data(data)
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_callback(exact("backtopanels"), bot_is_offline(back_to_panels_callback))?;
    plugin.on_callback(
        CallbackFilter::new().pattern("^BuyVPN_"),
        bot_is_offline(buy_vpn_panel_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern("^SelectDurationGroupForBuy:"),
        bot_is_offline(select_duration_group_for_buy_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern("^SelectPlan_"),
        bot_is_offline(select_plan_for_buy_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern("^CustomBuy_"),
        bot_is_offline(custom_buy_callback),
    )?;
    plugin.on_callback(
        exact("retry_buy_username"),
        bot_is_offline(retry_buy_username_callback),
    )?;
    plugin.on_callback(
        exact("generate_username"),
        bot_is_offline(generate_buy_username_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern("^ApplyCodeTakhfif"),
        bot_is_offline(apply_buy_discount_callback),
    )?;
    plugin.on_callback(
        exact("Confirm_buy"),
        bot_is_offline(confirm_discounted_buy_callback),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern("^confirm_purchase_"),
        bot_is_offline(confirm_buy_callback),
    )?;
    Ok(())
}
