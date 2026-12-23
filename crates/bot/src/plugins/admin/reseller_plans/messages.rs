use pgb_core::i18n::is_text;
use pgb_core::i18n::tr;
use pgb_domain::db::SqlValue;
use pgb_domain::format::conversions::gigabytes_to_bytes;
use pgb_domain::repo::reseller_plans;
use pgb_services::reseller::plan_changes::notify_plan_rate_change;
use pgb_services::reseller::plan_validation::validate_plan;
use serde_json::{Map, Value};

use super::callbacks::{
    ask_create_field, data_int, data_text, data_truthy, edit_error, plan_model_values,
    process_reseller_import_telegram_id, process_reseller_import_username, send_create_review,
};
use super::service::{
    format_reseller_plan_detail, plan_manage_buttons, reseller_plan_display_buttons,
    reseller_plan_display_config_text, reseller_plan_main_menu_buttons,
};
use super::states::{
    ADMIN_INPUT_STEPS, EDIT_FIELD_KEY, EDIT_PLAN_KEY, FIELD_KEY, MODE_KEY, STEP_ADD_FIELD,
    STEP_EDIT_BTN_ICON, STEP_EDIT_BTN_TEXT, STEP_EDIT_FIELD, STEP_IMPORT_TELEGRAM_ID, STEP_IMPORT_USERNAME,
    VALUE_KEY_PREFIX,
};
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder};
use crate::keyboards::common::extract_custom_emoji_document_id;
use crate::plugins::PluginContext;
use crate::shared::reseller_plan_guides::{
    ParsedNumber, create_fields, editable_fields, field_prompt, next_create_field, parse_plan_field,
};
use crate::state;

async fn show_plan_after_edit(event: &MessageEvent, plan_id: i64) -> HandlerResult {
    let ctx = event.ctx();
    let Some(plan) = reseller_plans::get_plan(&ctx.app.db, plan_id).await else {
        event
            .respond(tr("admin_reseller_plans.plan_not_found", &[]))
            .await?;
        return Ok(());
    };
    SendBuilder::new(
        ctx.tg.clone(),
        event.sender_id(),
        format_reseller_plan_detail(ctx, &plan).await?,
    )
    .buttons(plan_manage_buttons(&plan))
    .await?;
    Ok(())
}

fn parsed_value(value: ParsedNumber) -> Value {
    match value {
        ParsedNumber::Int(int) => Value::from(int),
        ParsedNumber::Float(float) => Value::from(float),
    }
}

async fn process_add_field(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let mode = data_truthy(ctx, user_id, MODE_KEY).await;
    let field = data_truthy(ctx, user_id, FIELD_KEY).await;
    let (Some(mode), Some(field)) = (mode, field) else {
        state::set_step(ctx, user_id, "panel").await;
        event
            .respond(tr("admin_reseller_plans.create_session_expired", &[]))
            .await?;
        return Ok(());
    };
    if !create_fields(&mode).contains(&field.as_str()) {
        state::set_step(ctx, user_id, "panel").await;
        event
            .respond(tr("admin_reseller_plans.create_session_expired", &[]))
            .await?;
        return Ok(());
    }
    let value = match parse_plan_field(&field, &mode, Some(msg)) {
        Ok(value) => value,
        Err(error) => {
            event
                .respond(format!("❌ {error}\n\n{}", field_prompt(&field, &mode)))
                .await?;
            return Ok(());
        }
    };
    state::set_data(
        ctx,
        user_id,
        &format!("{VALUE_KEY_PREFIX}{field}"),
        parsed_value(value),
    )
    .await;
    let _ = event.delete().await;
    let mut entered = Map::new();
    entered.insert(field.clone(), parsed_value(value));
    if field != "max_users"
        && let Some(raw_users) = data_text(ctx, user_id, &format!("{VALUE_KEY_PREFIX}max_users")).await
    {
        let users = pgb_services::pyval::py_float_str(&raw_users)
            .ok_or_else(|| anyhow::anyhow!("could not convert string to float: {raw_users:?}"))?;
        entered.insert("max_users".into(), Value::from(users.trunc() as i64));
    }
    match next_create_field(&mode, Some(&field), Some(&entered))? {
        Some(next) => ask_create_field(ctx, user_id, &mode, next, None, None).await,
        None => send_create_review(ctx, user_id).await,
    }
}

async fn process_edit_field(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let plan = match data_int(ctx, user_id, EDIT_PLAN_KEY).await {
        Some(plan_id) => reseller_plans::get_plan(db, plan_id).await,
        None => None,
    };
    let field = data_truthy(ctx, user_id, EDIT_FIELD_KEY).await;
    let (Some(plan), Some(field)) = (plan, field) else {
        state::set_step(ctx, user_id, "panel").await;
        event
            .respond(tr("admin_reseller_plans.edit_session_expired", &[]))
            .await?;
        return Ok(());
    };
    let Some(field) = editable_fields(&plan.pricing_mode, Some(&plan))
        .into_iter()
        .find(|name| *name == field)
    else {
        state::set_step(ctx, user_id, "panel").await;
        event
            .respond(tr("admin_reseller_plans.edit_session_expired", &[]))
            .await?;
        return Ok(());
    };
    let mode = plan.pricing_mode.clone();
    let value = match parse_plan_field(field, &mode, Some(msg)) {
        Ok(value) => value,
        Err(error) => {
            event
                .respond(format!("❌ {error}\n\n{}", field_prompt(field, &mode)))
                .await?;
            return Ok(());
        }
    };
    let (stored, sql): (Value, SqlValue) = match field {
        "data_limit" => {
            let bytes = if value.as_f64() != 0.0 {
                gigabytes_to_bytes(value.as_f64())
            } else {
                0
            };
            (Value::from(bytes), bytes.into())
        }
        "max_users" | "duration" => (Value::from(value.as_i64()), value.as_i64().into()),
        _ => (Value::from(value.as_f64()), value.as_f64().into()),
    };
    if let Some(rule_error) = edit_error(&plan, field, stored.clone()) {
        event
            .respond(format!("❌ {rule_error}\n\n{}", field_prompt(field, &mode)))
            .await?;
        return Ok(());
    }
    let old_rate = plan.unit_price;
    if !reseller_plans::update_plan(db, plan.id, vec![(field, sql)]).await {
        event.respond(tr("admin_reseller_plans.save_failed", &[])).await?;
        return Ok(());
    }
    if field == "unit_price" {
        notify_plan_rate_change(ctx, &plan, old_rate, value.as_f64(), user_id).await?;
    }
    state::set_step(ctx, user_id, "panel").await;
    let _ = event.delete().await;
    let mut values = plan_model_values(&plan);
    values.insert(field.into(), stored);
    match validate_plan(&values, Some(&mode)) {
        Some(remaining) => {
            event
                .respond(tr(
                    "admin_reseller_plans.saved_with_problem",
                    &[("problem", &remaining)],
                ))
                .await?;
        }
        None => {
            event.respond(tr("admin_reseller_plans.saved", &[])).await?;
        }
    }
    show_plan_after_edit(event, plan.id).await
}

async fn send_display_config(event: &MessageEvent, plan_id: i64) -> HandlerResult {
    let ctx = event.ctx();
    if let Some(plan) = reseller_plans::get_plan(&ctx.app.db, plan_id).await {
        SendBuilder::new(
            ctx.tg.clone(),
            event.sender_id(),
            reseller_plan_display_config_text(&plan),
        )
        .buttons(reseller_plan_display_buttons(plan_id, plan.panel_code))
        .await?;
    }
    Ok(())
}

async fn edit_plan_id(event: &MessageEvent, user_id: i64) -> anyhow::Result<i64> {
    let raw = data_text(event.ctx(), user_id, EDIT_PLAN_KEY)
        .await
        .unwrap_or_else(|| "None".into());
    pgb_telegram::format::pystr::py_int_str(&raw)
        .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {raw:?}"))
}

fn is_signed_digits(msg: &str) -> bool {
    let digits = msg.trim_start_matches('-');
    !digits.is_empty()
        && digits
            .chars()
            .all(|ch| pgb_telegram::format::pystr::decimal_value(u32::from(ch)).is_some())
}

async fn message_handler_reseller_plans(event: MessageEvent) -> HandlerResult {
    if !event.is_private() || !event.bot().is_admin(event.sender_id()) {
        return Ok(());
    }
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let msg = pgb_domain::pyfmt::py_strip(event.text()).to_string();
    let user_id = event.sender_id();

    if is_text("admin_menu.reseller_plans", &msg) {
        SendBuilder::new(ctx.tg.clone(), user_id, tr("admin_reseller_plans.menu", &[]))
            .buttons(reseller_plan_main_menu_buttons())
            .await?;
        return Ok(());
    }

    let step = state::get_step(ctx, user_id).await.unwrap_or_default();
    let has_text = !msg.is_empty();

    if step == STEP_IMPORT_USERNAME && has_text {
        return process_reseller_import_username(&event, user_id, &msg).await;
    }
    if step == STEP_IMPORT_TELEGRAM_ID && has_text {
        return process_reseller_import_telegram_id(&event, user_id, &msg).await;
    }
    if step == STEP_ADD_FIELD && has_text {
        return process_add_field(&event, user_id, &msg).await;
    }
    if step == STEP_EDIT_FIELD && has_text {
        return process_edit_field(&event, user_id, &msg).await;
    }

    if step == STEP_EDIT_BTN_TEXT {
        let plan_id = edit_plan_id(&event, user_id).await?;
        let text = if msg.to_lowercase() == "/skip" {
            SqlValue::null_text()
        } else {
            SqlValue::from(msg.as_str())
        };
        reseller_plans::update_plan(db, plan_id, vec![("display_button_text", text)]).await;
        state::set_step(ctx, user_id, "panel").await;
        let _ = event.delete().await;
        return send_display_config(&event, plan_id).await;
    }

    if step == STEP_EDIT_BTN_ICON {
        let plan_id = edit_plan_id(&event, user_id).await?;
        let mut icon_id = extract_custom_emoji_document_id(event.text(), event.entities(), event.media());
        if icon_id.is_none() && is_signed_digits(&msg) {
            icon_id = pgb_telegram::format::pystr::py_int_str(&msg);
        }
        let Some(icon_id) = icon_id else {
            event
                .respond(tr("admin_reseller_plans.emoji_or_id_only", &[]))
                .await?;
            return Ok(());
        };
        reseller_plans::update_plan(db, plan_id, vec![("button_icon", icon_id.into())]).await;
        state::set_step(ctx, user_id, "panel").await;
        let _ = event.delete().await;
        return send_display_config(&event, plan_id).await;
    }
    Ok(())
}

async fn reseller_plans_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || !event.is_private() {
        return false;
    }
    let msg = pgb_domain::pyfmt::py_strip(event.text()).to_string();
    if is_text("admin_menu.reseller_plans", &msg) {
        return true;
    }
    let step = state::get_step(event.ctx(), event.sender_id())
        .await
        .unwrap_or_default();
    if step == STEP_EDIT_BTN_ICON {
        return !msg.is_empty() || event.media().is_some();
    }
    ADMIN_INPUT_STEPS.contains(&step.as_str()) && !msg.is_empty()
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(reseller_plans_filter),
        message_handler_reseller_plans,
    )?;
    Ok(())
}
