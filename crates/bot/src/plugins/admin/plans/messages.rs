use pgb_core::i18n::is_text;
use pgb_core::i18n::tr;
use std::sync::OnceLock;

use pgb_domain::pyfmt::{float_repr, fmt_int_commas, py_int, py_strip};
use pgb_domain::repo::keyboards::{self as keyboard_repo, ButtonUpdate};
use pgb_domain::repo::panels as panels_repo;
use pgb_domain::repo::plans::{self, PlanBulkUpdate, PlanDisplayUpdate};
use pgb_services::Ctx;
use regex::Regex;
use serde_json::Number;

use super::keyboards::{back_pair, back_row, plan_main_menu_rows};
use super::service::{
    InfoTarget, PlanInfo, display_plan_info, edit_message, float_or_err, int_or_err, is_number, py_float,
    py_int_text, send_to, state_text,
};
use super::states::{ICON_STEPS, is_plan_input_step};
use super::texts::{ip_limit_text, plan_type_label, reset_strategy_add_label};
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter};
use crate::keyboards::common::extract_custom_emoji_document_id;
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::shared::keyboards::duration_buttons::{
    create_duration_display_config_submenu, duration_display_config_text, duration_keyboard_key,
    ensure_duration_button_record,
};
use crate::shared::keyboards::plan_buttons::{create_plan_display_config_submenu, plan_display_config_text};
use crate::state;

fn is_skip(msg: &str) -> bool {
    py_strip(msg).to_lowercase() == "/skip"
}

fn digit_value(text: Option<String>) -> Option<i64> {
    let text = text?;
    let digits = !text.is_empty()
        && text
            .chars()
            .all(|ch| pgb_telegram::format::pystr::decimal_value(u32::from(ch)).is_some());
    if digits { py_int_text(&text) } else { None }
}

async fn edit_or_respond(
    event: &MessageEvent,
    prev_msg_id: Option<String>,
    text: &str,
    buttons: InlineRows,
) -> anyhow::Result<Option<i32>> {
    if let Some(prev) = prev_msg_id
        && let Some(message_id) = py_int_text(&prev)
        && edit_message(event.ctx(), event.sender_id(), message_id as i32, text)
            .buttons(buttons.clone())
            .await
            .is_ok()
    {
        return Ok(Some(message_id as i32));
    }
    Ok(event.respond(text).buttons(buttons).await?.id)
}

fn id_text(id: Option<i32>) -> String {
    id.map(|id| id.to_string()).unwrap_or_else(|| "None".into())
}

fn duration_text(days: i64) -> String {
    if days == 0 {
        tr("format.usage_unlimited", &[])
    } else {
        tr("format.days", &[("count", &days)])
    }
}

fn amount_text(raw: Option<&str>) -> anyhow::Result<String> {
    match raw {
        Some(raw) => Ok(tr(
            "format.size_gigabytes",
            &[("value", &float_repr(float_or_err(raw)?))],
        )),
        None => Ok(tr("admin_plans.value_not_set", &[])),
    }
}

async fn add_plan_volume(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let _ = event.delete().await;
    let buttons = back_pair("BackToVolumeInput");
    let prev = state_text(ctx, user_id, "addPlan_volume_msg_id").await;
    if !is_number(msg) {
        edit_or_respond(event, prev, &tr("admin_plans.numbers_only", &[]), buttons).await?;
        return Ok(());
    }
    let hajm = float_or_err(msg)?;
    if hajm <= 0.0 && state_text(ctx, user_id, "plan_type").await.as_deref() == Some("volume") {
        edit_or_respond(event, prev, &tr("admin_plans.zero_volume", &[]), buttons).await?;
        return Ok(());
    }
    state::set_data(ctx, user_id, "addPlanHajm", msg).await;
    let text = tr("admin_plans.days_prompt", &[("volume", &float_repr(hajm))]);
    let sent = edit_or_respond(event, prev, &text, back_pair("BackToVolumeInput")).await?;
    state::set_data(ctx, user_id, "addPlan_time_msg_id", id_text(sent)).await;
    state::set_step(ctx, user_id, "addPlan_2").await;
    Ok(())
}

async fn add_plan_time(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let _ = event.delete().await;
    let prev = state_text(ctx, user_id, "addPlan_time_msg_id").await;
    if !is_number(msg) {
        edit_or_respond(
            event,
            prev,
            &tr("admin_plans.numbers_only", &[]),
            back_pair("BackToTimeInput"),
        )
        .await?;
        return Ok(());
    }
    let time_days = int_or_err(msg)?;
    state::set_data(ctx, user_id, "addPlanTime", msg).await;
    let hajm = state_text(ctx, user_id, "addPlanHajm").await;
    let hajm_text = amount_text(hajm.as_deref())?;
    let time_text = duration_text(time_days);
    let text = tr(
        "admin_plans.price_prompt",
        &[("volume", &hajm_text), ("duration", &time_text)],
    );
    let sent = edit_or_respond(event, prev, &text, back_pair("BackToTimeInput")).await?;
    state::set_data(ctx, user_id, "addPlan_price_msg_id", id_text(sent)).await;
    state::set_step(ctx, user_id, "addPlan_3").await;
    Ok(())
}

async fn add_plan_price(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let _ = event.delete().await;
    let prev = state_text(ctx, user_id, "addPlan_price_msg_id").await;
    if !is_number(msg) {
        edit_or_respond(
            event,
            prev,
            &tr("admin_plans.numbers_only", &[]),
            back_pair("BackToPriceInput"),
        )
        .await?;
        return Ok(());
    }
    let price = int_or_err(msg)?;
    state::set_data(ctx, user_id, "addPlanPrice", msg).await;
    let hajm = state_text(ctx, user_id, "addPlanHajm").await;
    let time_days = state_text(ctx, user_id, "addPlanTime").await;
    let hajm_text = amount_text(hajm.as_deref())?;
    let time_text = match time_days {
        Some(days) => duration_text(int_or_err(&days)?),
        None => tr("admin_plans.value_not_set", &[]),
    };
    let price_text = tr("plan_buttons.price_toman", &[("price", &fmt_int_commas(price))]);
    let text = tr(
        "admin_plans.ip_limit_prompt",
        &[
            ("volume", &hajm_text),
            ("duration", &time_text),
            ("price", &price_text),
        ],
    );
    let sent = edit_or_respond(event, prev, &text, back_pair("BackToPriceInput")).await?;
    state::set_data(ctx, user_id, "addPlan_ip_limit_msg_id", id_text(sent)).await;
    state::set_step(ctx, user_id, "addPlan_4").await;
    Ok(())
}

fn required(value: Option<String>, name: &str) -> anyhow::Result<String> {
    value.ok_or_else(|| anyhow::anyhow!("missing plan wizard value {name}"))
}

async fn add_plan_finish(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let _ = event.delete().await;
    if !is_number(msg) {
        event
            .respond(tr("admin_plans.numbers_only", &[]))
            .buttons(back_pair("BackToIPLimitInput"))
            .await?;
        return Ok(());
    }
    let hajm = state_text(ctx, user_id, "addPlanHajm").await;
    let time_plan = state_text(ctx, user_id, "addPlanTime").await;
    let price = state_text(ctx, user_id, "addPlanPrice").await;
    let Some(panel_code) = state_text(ctx, user_id, "selected_panel").await else {
        event.respond(tr("admin_plans.panel_not_selected", &[])).await?;
        return Ok(());
    };
    let plan_type = state_text(ctx, user_id, "plan_type")
        .await
        .unwrap_or_else(|| "volume".into());
    let reset_strategy = state_text(ctx, user_id, "reset_strategy")
        .await
        .unwrap_or_else(|| "no_reset".into());

    let ip_limit = int_or_err(msg)?;
    let price = int_or_err(&required(price, "price")?)?;
    let storage = float_or_err(&required(hajm, "storage")?)?;
    let duration = int_or_err(&required(time_plan, "duration")?)?;
    let panel_code = int_or_err(&panel_code)?;
    plans::add_plan(
        db,
        &Number::from(price),
        &Number::from_f64(storage).unwrap_or_else(|| Number::from(0)),
        duration,
        panel_code,
        &plan_type,
        &reset_strategy,
        ip_limit,
    )
    .await;

    let plan_id = plans::get_all_plans(db, Some(panel_code), None)
        .await
        .into_iter()
        .filter(|plan| {
            plan.price == price as f64
                && plan.storage == storage
                && plan.duration == duration
                && plan.plan_type == plan_type
                && plan.data_limit_reset_strategy == reset_strategy
                && plan.ip_limit == ip_limit
        })
        .map(|plan| plan.id)
        .max();

    if let Some(prev) = state_text(ctx, user_id, "addPlan_ip_limit_msg_id").await
        && let Some(prev) = py_int_text(&prev)
    {
        let _ = ctx.tg.delete_messages(user_id, &[prev as i32], true).await;
    }

    let reset_text = reset_strategy_add_label(&reset_strategy);
    let success = tr(
        "admin_plans.plan_added",
        &[
            ("plan_type", &plan_type_label(&plan_type)),
            ("price", &fmt_int_commas(price)),
            ("volume", &float_repr(storage)),
            ("duration", &duration),
            ("reset", &reset_text),
            ("ip_limit", &ip_limit_text(ip_limit)),
        ],
    );
    let mut buttons: InlineRows = Vec::new();
    if let Some(plan_id) = plan_id.filter(|id| *id != 0) {
        buttons.push(vec![InlineButton::inline(
            tr("admin_plans.delete_this_plan_button", &[]),
            format!("delete_plan:{plan_id}"),
        )]);
    }
    buttons.extend(plan_main_menu_rows());
    event.respond(success).buttons(buttons).await?;
    state::set_step(ctx, user_id, "panel").await;
    state::clear_user(ctx, user_id).await;
    Ok(())
}

enum EditField {
    Price,
    Storage,
    Duration,
    IpLimit,
}

async fn edit_plan_field(event: &MessageEvent, user_id: i64, msg: &str, field: EditField) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    if !is_number(msg) {
        event.respond(tr("admin_plans.numbers_only", &[])).await?;
        return Ok(());
    }
    let key = match field {
        EditField::Price => "edit_price",
        EditField::Storage => "edit_storage",
        EditField::Duration => "edit_duration",
        EditField::IpLimit => "edit_ip_limit",
    };
    let plan_id =
        crate::plugins::admin::plans::service::value_text(&state::get_data(ctx, user_id, key).await)
            .unwrap_or_default();
    let extra = match field {
        EditField::Price => {
            plans::update_plan(db, plan_id.as_str(), Some(float_or_err(msg)?), None, None, None).await;
            tr("admin_plans.price_updated", &[])
        }
        EditField::Storage => {
            plans::update_plan(db, plan_id.as_str(), None, Some(float_or_err(msg)?), None, None).await;
            tr("admin_plans.volume_updated", &[])
        }
        EditField::Duration => {
            plans::update_plan(db, plan_id.as_str(), None, None, Some(int_or_err(msg)?), None).await;
            tr("admin_plans.duration_updated", &[])
        }
        EditField::IpLimit => {
            let ip_limit = int_or_err(msg)?;
            plans::update_plan(db, plan_id.as_str(), None, None, None, Some(ip_limit)).await;
            let limit_text = if ip_limit == 0 {
                tr("format.unlimited", &[])
            } else {
                tr("format.ip_limit", &[("count", &ip_limit)])
            };
            tr("admin_plans.ip_limit_updated", &[("limit", &limit_text)])
        }
    };
    let panel_code = crate::plugins::admin::plans::service::value_text(
        &state::get_data(ctx, user_id, "selected_panel_manage").await,
    );
    let message_id = state_text(ctx, user_id, "edit_plan_message_id").await;
    let current_page = match state_text(ctx, user_id, "plan_list_page").await {
        Some(page) => int_or_err(&page)?,
        None => 1,
    };
    let target = match message_id {
        Some(id) => InfoTarget::Message(int_or_err(&id)? as i32),
        None => InfoTarget::Send,
    };
    display_plan_info(
        ctx,
        PlanInfo {
            plan_id: &plan_id,
            user_id,
            panel_code,
            extra_message: Some(&extra),
            show_edit_buttons: true,
            current_page,
        },
        target,
    )
    .await?;
    state::clear_user(ctx, user_id).await;
    state::set_step(ctx, user_id, "panel").await;
    Ok(())
}

fn step_part(step: &str, index: usize) -> anyhow::Result<Option<i64>> {
    match step.split(':').nth(index) {
        Some(part) => int_or_err(part).map(Some),
        None => Ok(None),
    }
}

async fn edit_duration_display(event: &MessageEvent, user_id: i64, msg: &str, step: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let panel_code = step_part(step, 1)?;
    let duration = step_part(step, 2)?;
    let (Some(panel_code), Some(duration)) = (panel_code, duration) else {
        event.respond(tr("admin_plans.invalid_data", &[])).await?;
        return Ok(());
    };
    let key = duration_keyboard_key(panel_code, duration);
    let success = if is_skip(msg) {
        keyboard_repo::delete_button(db, &key).await;
        tr("admin_plans.custom_text_deleted", &[])
    } else {
        ensure_duration_button_record(db, panel_code, duration).await;
        if keyboard_repo::set_button_text(db, &key, py_strip(msg), None).await {
            tr("admin_plans.text_saved", &[])
        } else {
            tr("admin_plans.save_failed", &[])
        }
    };
    let button = keyboard_repo::get_button(db, &key).await;
    let prev = state_text(ctx, user_id, "edit_duration_display_msg_id").await;
    let config_buttons = create_duration_display_config_submenu(panel_code, duration);
    let body = format!(
        "{success}\n\n{}",
        duration_display_config_text(panel_code, duration, button.as_ref())
    );
    edit_or_respond(event, prev, &body, config_buttons).await?;
    state::delete_data(ctx, user_id, "edit_duration_display_msg_id").await;
    state::set_step(ctx, user_id, "panel").await;
    Ok(())
}

fn custom_emoji_id(event: &MessageEvent) -> Option<i64> {
    extract_custom_emoji_document_id(event.text(), event.entities(), event.media())
}

async fn duration_set_icon(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let panel_code = digit_value(state_text(ctx, user_id, "duration_btn_panel_code").await);
    let duration = digit_value(state_text(ctx, user_id, "duration_btn_duration").await);
    let (Some(panel_code), Some(duration)) = (panel_code, duration) else {
        event.respond(tr("admin_plans.invalid_data", &[])).await?;
        state::set_step(ctx, user_id, "panel").await;
        return Ok(());
    };
    let key = duration_keyboard_key(panel_code, duration);
    let saved = if !msg.is_empty() && is_skip(msg) {
        ensure_duration_button_record(db, panel_code, duration).await;
        keyboard_repo::set_button(
            db,
            &key,
            ButtonUpdate {
                clear_icon: true,
                ..ButtonUpdate::default()
            },
        )
        .await
    } else {
        let Some(icon_id) = custom_emoji_id(event) else {
            event
                .respond(tr("admin_plans.premium_emoji_only", &[]))
                .buttons(back_row(format!("edit_duration_display:{panel_code}:{duration}")))
                .await?;
            return Ok(());
        };
        ensure_duration_button_record(db, panel_code, duration).await;
        keyboard_repo::set_button(
            db,
            &key,
            ButtonUpdate {
                button_icon: Some(icon_id),
                ..ButtonUpdate::default()
            },
        )
        .await
    };
    state::delete_data(ctx, user_id, "duration_btn_panel_code").await;
    state::delete_data(ctx, user_id, "duration_btn_duration").await;
    state::set_step(ctx, user_id, "panel").await;
    let button = keyboard_repo::get_button(db, &key).await;
    let head = if saved {
        tr("admin_plans.icon_saved", &[])
    } else {
        tr("admin_plans.save_failed", &[])
    };
    event
        .respond(format!(
            "{head}\n\n{}",
            duration_display_config_text(panel_code, duration, button.as_ref())
        ))
        .buttons(create_duration_display_config_submenu(panel_code, duration))
        .await?;
    Ok(())
}

async fn plan_and_panel(
    ctx: &Ctx,
    plan_id: i64,
) -> anyhow::Result<(pgb_domain::models::Plan, Option<pgb_domain::models::Panels>)> {
    let plan = plans::get_plan(&ctx.app.db, plan_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("plan {plan_id} not found"))?;
    let panel = panels_repo::get_panel_by_code(&ctx.app.db, plan.panel_code).await?;
    Ok((plan, panel))
}

async fn edit_plan_display(event: &MessageEvent, user_id: i64, msg: &str, step: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let plan_id = step_part(step, 1)?;
    let current_page = step_part(step, 2)?.unwrap_or(1);
    let Some(plan_id) = plan_id.filter(|id| *id != 0) else {
        event.respond(tr("admin_plans.invalid_plan", &[])).await?;
        return Ok(());
    };
    let panel = match plans::get_plan(db, plan_id).await {
        Some(plan) => panels_repo::get_panel_by_code(db, plan.panel_code).await?,
        None => None,
    };
    let success = if is_skip(msg) {
        plans::update_plan_display(
            db,
            plan_id,
            PlanDisplayUpdate {
                display_button_text: Some(None),
                ..PlanDisplayUpdate::default()
            },
        )
        .await;
        tr("admin_plans.custom_text_deleted_auto", &[])
    } else {
        let saved = plans::update_plan_display(
            db,
            plan_id,
            PlanDisplayUpdate {
                display_button_text: Some(Some(py_strip(msg).to_string())),
                ..PlanDisplayUpdate::default()
            },
        )
        .await;
        if saved {
            tr("admin_plans.button_text_saved", &[])
        } else {
            tr("admin_plans.save_failed", &[])
        }
    };
    let plan = plans::get_plan(db, plan_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("plan {plan_id} not found"))?;
    let prev = state_text(ctx, user_id, "edit_plan_display_msg_id").await;
    let config_buttons = create_plan_display_config_submenu(plan_id, current_page);
    let body = format!("{success}\n\n{}", plan_display_config_text(&plan, panel.as_ref()));
    edit_or_respond(event, prev, &body, config_buttons).await?;
    state::delete_data(ctx, user_id, "edit_plan_display_msg_id").await;
    state::set_step(ctx, user_id, "panel").await;
    Ok(())
}

async fn plan_set_icon(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let plan_id = digit_value(state_text(ctx, user_id, "plan_btn_plan_id").await);
    let current_page = digit_value(state_text(ctx, user_id, "plan_btn_page").await).unwrap_or(1);
    let Some(plan_id) = plan_id.filter(|id| *id != 0) else {
        event.respond(tr("admin_plans.plan_not_found", &[])).await?;
        state::set_step(ctx, user_id, "panel").await;
        return Ok(());
    };
    let saved = if !msg.is_empty() && is_skip(msg) {
        plans::update_plan_display(
            db,
            plan_id,
            PlanDisplayUpdate {
                clear_button_icon: true,
                ..PlanDisplayUpdate::default()
            },
        )
        .await
    } else {
        let Some(icon_id) = custom_emoji_id(event) else {
            event
                .respond(tr("admin_plans.emoji_without_id", &[]))
                .buttons(back_row(format!("edit_plan_display:{plan_id}:{current_page}")))
                .await?;
            return Ok(());
        };
        plans::update_plan_display(
            db,
            plan_id,
            PlanDisplayUpdate {
                button_icon: Some(Some(icon_id)),
                ..PlanDisplayUpdate::default()
            },
        )
        .await
    };
    state::delete_data(ctx, user_id, "plan_btn_plan_id").await;
    state::delete_data(ctx, user_id, "plan_btn_page").await;
    state::set_step(ctx, user_id, "panel").await;
    let (plan, panel) = plan_and_panel(ctx, plan_id).await?;
    let head = if saved {
        tr("admin_plans.icon_saved", &[])
    } else {
        tr("admin_plans.save_failed", &[])
    };
    event
        .respond(format!(
            "{head}\n\n{}",
            plan_display_config_text(&plan, panel.as_ref())
        ))
        .buttons(create_plan_display_config_submenu(plan_id, current_page))
        .await?;
    Ok(())
}

fn bulk_patterns() -> &'static (Regex, Regex) {
    static PATTERNS: OnceLock<(Regex, Regex)> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        (
            Regex::new(r"=\s*,").expect("valid regex"),
            Regex::new(r"(\d+)\s+(\w+=)").expect("valid regex"),
        )
    })
}

fn float_to_int(value: f64) -> Result<Option<i64>, String> {
    if value.is_nan() {
        return Ok(None);
    }
    if value.is_infinite() {
        return Err("cannot convert float infinity to integer".into());
    }
    Ok(Some(py_int(value)))
}

fn parse_bulk_line(line: &str) -> Result<Option<PlanBulkUpdate>, String> {
    let (equals_comma, number_word) = bulk_patterns();
    let line = py_strip(&line.replace('`', "")).to_string();
    let line = equals_comma.replace_all(&line, "=").into_owned();
    let line = number_word.replace_all(&line, "$1, $2").into_owned();

    let mut plan_id = None;
    let mut price = None;
    let mut data_limit = None;
    let mut time = None;
    let mut ip_limit = None;
    for part in line.split(',') {
        let part = py_strip(part);
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let key = py_strip(key);
        let value = py_strip(value);
        if value.is_empty() {
            continue;
        }
        let value = py_strip(value.trim_end_matches(','));
        if value.is_empty() {
            continue;
        }
        match key {
            "id" => {
                if let Some(id) = py_int_text(value) {
                    plan_id = Some(id);
                }
            }
            "price" => {
                if let Some(parsed) = py_float(value) {
                    price = Some(parsed);
                }
            }
            "data_limit" => {
                if let Some(parsed) = py_float(value)
                    && let Some(parsed) = float_to_int(parsed)?
                {
                    data_limit = Some(parsed);
                }
            }
            "time" => {
                if let Some(parsed) = py_int_text(value) {
                    time = Some(parsed);
                }
            }
            "ip_limit" => {
                if let Some(parsed) = py_int_text(value) {
                    ip_limit = Some(parsed);
                }
            }
            _ => {}
        }
    }

    let Some(plan_id) = plan_id else {
        return Ok(None);
    };
    if data_limit.is_some_and(|value| value <= 0)
        || price.is_some_and(|value| value < 0.0)
        || time.is_some_and(|value| value <= 0)
        || ip_limit.is_some_and(|value| value < 0)
    {
        return Ok(None);
    }
    Ok(Some(PlanBulkUpdate {
        plan_id: Some(plan_id),
        price,
        storage: data_limit.map(|value| value as f64),
        duration: time,
        ip_limit,
    }))
}

fn parse_bulk_updates(msg: &str) -> Result<Vec<PlanBulkUpdate>, String> {
    let mut updates = Vec::new();
    for line in py_strip(msg).split('\n') {
        let line = py_strip(line);
        if line.is_empty()
            || line.starts_with("✏️")
            || line.starts_with("📝")
            || line.starts_with("**")
            || line.starts_with('=')
            || !line.contains("id=")
        {
            continue;
        }
        if let Some(update) = parse_bulk_line(line)? {
            updates.push(update);
        }
    }
    Ok(updates)
}

fn opt_int(value: Option<f64>) -> i64 {
    py_int(value.unwrap_or(0.0))
}

async fn bulk_update(event: &MessageEvent, user_id: i64, msg: &str) -> HandlerResult {
    let ctx = event.ctx();
    let updates = match parse_bulk_updates(msg) {
        Ok(updates) => updates,
        Err(err) => {
            tracing::error!("Error in bulk update plans: {err}");
            event
                .respond(tr("admin_plans.bulk_parse_failed", &[("error", &err)]))
                .await?;
            return Ok(());
        }
    };
    if updates.is_empty() {
        event.respond(tr("admin_plans.bulk_no_data", &[])).await?;
        return Ok(());
    }
    let message_id = state_text(ctx, user_id, "bulk_update_plans_message_id").await;
    let panel_code = state_text(ctx, user_id, "bulk_update_plans_panel_code").await;
    let result = plans::bulk_update_plans(&ctx.app.db, updates).await;

    if result.success {
        let mut text = tr("admin_plans.bulk_done", &[("count", &result.updated_count)]);
        if let Some(changed) = result.changed_plans.as_ref().filter(|c| !c.is_empty()) {
            text.push_str(&tr("admin_plans.bulk_changed_header", &[]));
            for plan in changed {
                let (old, new) = (&plan.old_values, &plan.new_values);
                let mut changes = Vec::new();
                if new.price.is_some() {
                    changes.push(format!("price: {} → {}", opt_int(old.price), opt_int(new.price)));
                }
                if new.storage.is_some() {
                    changes.push(format!(
                        "data_limit: {} → {}",
                        opt_int(old.storage),
                        opt_int(new.storage)
                    ));
                }
                if let Some(duration) = new.duration {
                    changes.push(format!("time: {} → {duration}", old.duration.unwrap_or_default()));
                }
                if let Some(ip_limit) = new.ip_limit {
                    changes.push(format!(
                        "ip_limit: {} → {ip_limit}",
                        old.ip_limit.unwrap_or_default()
                    ));
                }
                text.push_str(&format!("ID {}: {}\n", plan.plan_id, changes.join(", ")));
            }
            text.push_str("```");
        }
        if !result.errors.is_empty() {
            text.push_str(&tr("admin_plans.bulk_errors_header", &[]));
            for error in result.errors.iter().take(10) {
                text.push_str(&format!("• {error}\n"));
            }
            if result.errors.len() > 10 {
                text.push_str(&tr(
                    "admin_plans.bulk_more_errors",
                    &[("count", &(result.errors.len() - 10))],
                ));
            }
        }
        if let Some(message_id) = message_id {
            let deleted = match py_int_text(&message_id) {
                Some(id) => ctx
                    .tg
                    .delete_messages(user_id, &[id as i32], true)
                    .await
                    .map_err(|err| err.to_string()),
                None => Err(format!("invalid literal for int() with base 10: {message_id:?}")),
            };
            if let Err(err) = deleted {
                tracing::error!("Error deleting previous message: {err}");
            }
        }
        let buttons: Option<InlineRows> = panel_code.map(|code| back_row(format!("ManagePlans_{code}")));
        event.respond(text).buttons(buttons).await?;
    } else {
        let mut text = tr("admin_plans.bulk_failed_header", &[]);
        for error in result.errors.iter().take(10) {
            text.push_str(&format!("• {error}\n"));
        }
        event.respond(text).await?;
    }
    state::clear_user(ctx, user_id).await;
    state::set_step(ctx, user_id, "panel").await;
    Ok(())
}

async fn message_handler_plans(event: MessageEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    let msg = event.text().to_string();
    let user_id = event.sender_id();

    if is_text("admin_menu.plans", &msg) {
        send_to(ctx, user_id, tr("admin_plans.menu_prompt", &[]))
            .buttons(plan_main_menu_rows())
            .await?;
        return Ok(());
    }
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();
    let has_text = !msg.is_empty();
    let has_media = event.media().is_some();
    match step.as_str() {
        "addPlan_1" if has_text => add_plan_volume(&event, user_id, &msg).await,
        "addPlan_2" if has_text => add_plan_time(&event, user_id, &msg).await,
        "addPlan_3" if has_text => add_plan_price(&event, user_id, &msg).await,
        "addPlan_4" if has_text => add_plan_finish(&event, user_id, &msg).await,
        "edit_price" if has_text => edit_plan_field(&event, user_id, &msg, EditField::Price).await,
        "edit_storage" if has_text => edit_plan_field(&event, user_id, &msg, EditField::Storage).await,
        "edit_duration" if has_text => edit_plan_field(&event, user_id, &msg, EditField::Duration).await,
        "edit_ip_limit" if has_text => edit_plan_field(&event, user_id, &msg, EditField::IpLimit).await,
        _ if has_text && step.starts_with("edit_duration_display:") => {
            edit_duration_display(&event, user_id, &msg, &step).await
        }
        "duration_btn_set_icon" if has_text || has_media => duration_set_icon(&event, user_id, &msg).await,
        _ if has_text && step.starts_with("edit_plan_display:") => {
            edit_plan_display(&event, user_id, &msg, &step).await
        }
        "plan_btn_set_icon" if has_text || has_media => plan_set_icon(&event, user_id, &msg).await,
        "bulk_update_plans" if has_text => bulk_update(&event, user_id, &msg).await,
        _ => Ok(()),
    }
}

async fn plans_message_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) || !event.is_private() {
        return false;
    }
    let msg = py_strip(event.text()).to_string();
    if is_text("admin_menu.plans", &msg) {
        return true;
    }
    let step = state::get_step(event.ctx(), event.sender_id())
        .await
        .unwrap_or_default();
    if ICON_STEPS.contains(&step.as_str()) && (!msg.is_empty() || event.media().is_some()) {
        return true;
    }
    if is_plan_input_step(&step) && !msg.is_empty() {
        return true;
    }
    if step.starts_with("edit_duration_display:") && !msg.is_empty() {
        return true;
    }
    step.starts_with("edit_plan_display:") && !msg.is_empty()
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(plans_message_filter),
        message_handler_plans,
    )?;
    Ok(())
}
