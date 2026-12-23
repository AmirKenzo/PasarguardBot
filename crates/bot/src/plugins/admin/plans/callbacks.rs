use pgb_core::i18n::tr;
use pgb_domain::models::Plan;
use pgb_domain::pyfmt::{float_repr, fmt_int_commas, py_int};
use pgb_domain::repo::keyboards::{self as keyboard_repo, ButtonUpdate};
use pgb_domain::repo::panels as panels_repo;
use pgb_domain::repo::plans::{self, PlanDisplayUpdate};
use pgb_services::Ctx;
use pgb_services::webapp::panel_settings::panel_display_mode;

use super::keyboards::{back_pair, back_row, plan_main_menu_rows, plan_type_rows, reset_strategy_rows};
use super::service::{
    InfoTarget, PlanInfo, display_plan_info, display_plans, edit_message, float_or_err, int_or_err,
    load_plans, send_to, sort_by_storage, state_text, value_text,
};
use super::states::PANEL_LIMIT;
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::keyboards::registry::style_label;
use crate::middlewares::decorators::bot_is_offline;
use crate::plugins::PluginContext;
use crate::shared::keyboards::duration_buttons::{
    build_manage_duration_buttons_view, cleanup_all_orphan_duration_buttons,
    cleanup_duration_button_after_plan_delete, create_duration_display_config_submenu,
    duration_display_config_text, duration_keyboard_key, ensure_duration_button_record,
    get_orphan_duration_values,
};
use crate::shared::keyboards::plan_buttons::{
    build_default_plan_button_text, create_plan_display_config_submenu, plan_display_config_text,
};
use crate::state;

const ADD_PLAN_STATE_KEYS: [&str; 9] = [
    "addPlanHajm",
    "addPlanTime",
    "addPlanPrice",
    "plan_type",
    "reset_strategy",
    "addPlan_volume_msg_id",
    "addPlan_time_msg_id",
    "addPlan_price_msg_id",
    "addPlan_ip_limit_msg_id",
];

fn part<'a>(parts: &[&'a str], index: usize) -> anyhow::Result<&'a str> {
    parts
        .get(index)
        .copied()
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))
}

fn int_part(parts: &[&str], index: usize) -> anyhow::Result<i64> {
    int_or_err(part(parts, index)?)
}

fn page_part(parts: &[&str], index: usize) -> anyhow::Result<i64> {
    match parts.get(index) {
        Some(raw) => int_or_err(raw),
        None => Ok(1),
    }
}

fn underscore_part(data: &str) -> anyhow::Result<&str> {
    data.split('_')
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))
}

async fn panel_rows(ctx: &Ctx, prefix: &str) -> anyhow::Result<Option<InlineRows>> {
    let panels = panels_repo::get_all_panels(&ctx.app.db).await?;
    if panels.is_empty() {
        return Ok(None);
    }
    let mut rows: InlineRows = panels
        .iter()
        .map(|panel| {
            let status = if panel.enable == Some(true) { "✅" } else { "❌" };
            vec![InlineButton::inline(
                format!("{status} {}", panel.name),
                format!("{prefix}{}", panel.code),
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        "BackToPlanMainMenu",
    )]);
    Ok(Some(rows))
}

async fn edit_duration_config(event: &CallbackEvent, panel_code: i64, duration: i64) -> HandlerResult {
    let button =
        keyboard_repo::get_button(&event.ctx().app.db, &duration_keyboard_key(panel_code, duration)).await;
    event
        .edit(duration_display_config_text(
            panel_code,
            duration,
            button.as_ref(),
        ))
        .buttons(create_duration_display_config_submenu(panel_code, duration))
        .await?;
    Ok(())
}

async fn edit_duration_view(event: &CallbackEvent, panel_code: i64) -> HandlerResult {
    let (text, rows) = build_manage_duration_buttons_view(&event.ctx().app.db, panel_code).await;
    event.edit(text).buttons(rows).await?;
    Ok(())
}

async fn edit_plan_config(event: &CallbackEvent, plan: &Plan, current_page: i64) -> HandlerResult {
    let panel = panels_repo::get_panel_by_code(&event.ctx().app.db, plan.panel_code).await?;
    event
        .edit(plan_display_config_text(plan, panel.as_ref()))
        .buttons(create_plan_display_config_submenu(plan.id, current_page))
        .await?;
    Ok(())
}

async fn reload_plan(ctx: &Ctx, plan_id: i64) -> anyhow::Result<Plan> {
    plans::get_plan(&ctx.app.db, plan_id)
        .await
        .ok_or_else(|| anyhow::anyhow!("plan {plan_id} not found"))
}

async fn start_field_edit(event: &CallbackEvent, data: &str, key: &str, prompt: &str) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let plan_id = int_or_err(underscore_free_split(data, 1)?)?;
    let panel_code = value_text(&state::get_data(ctx, user_id, "selected_panel_manage").await);
    let current_page = match state_text(ctx, user_id, "plan_list_page").await {
        Some(page) => int_or_err(&page)?,
        None => 1,
    };
    state::set_data(ctx, user_id, key, plan_id).await;
    state::set_data(
        ctx,
        user_id,
        "edit_plan_message_id",
        event.message_id().to_string(),
    )
    .await;
    display_plan_info(
        ctx,
        PlanInfo {
            plan_id: &plan_id.to_string(),
            user_id,
            panel_code,
            extra_message: Some(prompt),
            show_edit_buttons: false,
            current_page,
        },
        InfoTarget::Callback(event),
    )
    .await?;
    state::set_step(ctx, user_id, key).await;
    Ok(())
}

fn underscore_free_split(data: &str, index: usize) -> anyhow::Result<&str> {
    data.split(':')
        .nth(index)
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))
}

fn price_list_text(title: String, plans: &[Plan]) -> String {
    let mut message = title;
    for plan in plans {
        let ip_limit_text = if plan.ip_limit == 0 {
            tr("format.unlimited", &[])
        } else {
            tr("format.ip_limit", &[("count", &plan.ip_limit)])
        };
        message.push_str(&tr(
            "admin_plans.price_list_line",
            &[
                ("volume", &float_repr(plan.storage)),
                ("duration", &plan.duration),
                ("price", &fmt_int_commas(py_int(plan.price))),
                ("ip_limit", &ip_limit_text),
            ],
        ));
    }
    message
}

async fn sorted_price_list(
    event: &CallbackEvent,
    panel_code: i64,
    title: String,
    sort: fn(&mut [Plan]),
) -> HandlerResult {
    let mut plans = plans::get_all_plans(&event.ctx().app.db, Some(panel_code), None).await;
    sort(&mut plans);
    event
        .edit(price_list_text(title, &plans))
        .buttons(back_row(format!("GetPlansPriceList_{panel_code}")))
        .await?;
    Ok(())
}

async fn delete_plan(event: &CallbackEvent, data: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let plan_id = int_or_err(underscore_free_split(data, 1)?)?;
    let plan = plans::get_plan(db, plan_id).await;
    let plan_panel_code = plan.as_ref().map(|plan| plan.panel_code);
    let plan_duration = plan.as_ref().map(|plan| plan.duration);

    plans::delete_plan(db, plan_id).await;
    if let (Some(panel_code), Some(duration)) = (plan_panel_code, plan_duration) {
        cleanup_duration_button_after_plan_delete(db, panel_code, duration).await;
    }
    event.answer_alert(tr("admin_plans.deleted", &[])).await?;

    let panel_code = state_text(ctx, user_id, "selected_panel_manage").await;
    let current_page = state_text(ctx, user_id, "plan_list_page").await;
    let from_list = match (&panel_code, &current_page, plan_panel_code) {
        (Some(code), Some(_), Some(plan_code)) if plan_code != 0 => int_or_err(code)? == plan_code,
        _ => false,
    };
    if from_list {
        let panel_code = int_or_err(&panel_code.unwrap_or_default())?;
        let mut current_page = int_or_err(&current_page.unwrap_or_default())?;
        let mut remaining = plans::get_all_plans(db, Some(panel_code), None).await;
        if remaining.is_empty() {
            event
                .edit(tr("admin_plans.deleted_none_left", &[]))
                .buttons(plan_main_menu_rows())
                .await?;
            return Ok(());
        }
        sort_by_storage(&mut remaining);
        let num_pages = remaining.len().div_ceil(PANEL_LIMIT) as i64;
        if current_page > num_pages {
            current_page = if num_pages > 0 { num_pages } else { 1 };
        }
        state::set_data(ctx, user_id, "plan_list_page", current_page.to_string()).await;
        display_plans(ctx, user_id, &panel_code.to_string(), current_page, Some(event)).await?;
    } else {
        event
            .edit(tr("admin_plans.deleted_menu", &[]))
            .buttons(plan_main_menu_rows())
            .await?;
    }
    Ok(())
}

async fn update_all_plans(event: &CallbackEvent, data: &str) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let panel_code = int_or_err(underscore_part(data)?)?;
    let mut plans = plans::get_all_plans(&ctx.app.db, Some(panel_code), None).await;
    plans.sort_by(|a, b| a.duration.cmp(&b.duration).then(a.storage.total_cmp(&b.storage)));
    if plans.is_empty() {
        event.answer_alert(tr("admin_plans.no_plans_alert", &[])).await?;
        return Ok(());
    }
    let mut rows = String::new();
    let head = tr("admin_plans.bulk_prompt", &[]).to_string();
    for plan in &plans {
        rows.push_str(&format!(
            "id={}, price={}, data_limit={}, time={}, ip_limit={}\n",
            plan.id,
            py_int(plan.price),
            py_int(plan.storage),
            plan.duration,
            plan.ip_limit
        ));
    }
    event
        .edit(format!("{head}{rows}```"))
        .buttons(vec![vec![InlineButton::inline(
            tr("admin_plans.cancel_bulk_button", &[]),
            "CancelBulkUpdatePlans",
        )]])
        .await?;
    state::set_data(
        ctx,
        user_id,
        "bulk_update_plans_message_id",
        event.message_id().to_string(),
    )
    .await;
    state::set_data(
        ctx,
        user_id,
        "bulk_update_plans_panel_code",
        panel_code.to_string(),
    )
    .await;
    state::set_step(ctx, user_id, "bulk_update_plans").await;
    Ok(())
}

async fn edit_or_send(
    ctx: &Ctx,
    user_id: i64,
    msg_id_key: &str,
    text: &str,
    buttons: InlineRows,
) -> HandlerResult {
    if let Some(prev) = state_text(ctx, user_id, msg_id_key).await {
        let edited = match int_or_err(&prev) {
            Ok(id) => edit_message(ctx, user_id, id as i32, text)
                .buttons(buttons.clone())
                .await
                .is_ok(),
            Err(_) => false,
        };
        if edited {
            return Ok(());
        }
    }
    let sent = send_to(ctx, user_id, text).buttons(buttons).await?;
    let id = sent.id.map(|id| id.to_string()).unwrap_or_else(|| "None".into());
    state::set_data(ctx, user_id, msg_id_key, id).await;
    Ok(())
}

fn amount_text(raw: Option<&str>, kind: u8) -> anyhow::Result<String> {
    let Some(raw) = raw else {
        return Ok(tr("admin_plans.value_not_set", &[]));
    };
    Ok(match kind {
        0 => tr(
            "format.size_gigabytes",
            &[("value", &float_repr(float_or_err(raw)?))],
        ),
        1 => tr("format.days", &[("count", &(int_or_err(raw)?))]),
        _ => tr(
            "plan_buttons.price_toman",
            &[("price", &fmt_int_commas(int_or_err(raw)?))],
        ),
    })
}

async fn inline_callback(event: CallbackEvent) -> HandlerResult {
    if !event.is_private() {
        return Ok(());
    }
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let data = event.data_str();
    let user_id = event.sender_id();
    let data = data.as_str();

    if data == "PlanAddSelectPanel" {
        let Some(rows) = panel_rows(ctx, "AddPlans_").await? else {
            event.respond(tr("admin_plans.no_panel", &[])).await?;
            return Ok(());
        };
        event
            .edit(tr("admin_plans.select_panel_to_add", &[]))
            .buttons(rows)
            .await?;
    } else if data == "PlanManageSelectPanel" {
        let Some(rows) = panel_rows(ctx, "ManagePlans_").await? else {
            event.respond(tr("admin_plans.no_panel", &[])).await?;
            return Ok(());
        };
        event
            .edit(tr("admin_plans.select_panel_to_manage", &[]))
            .buttons(rows)
            .await?;
    } else if data == "BackToPlanMainMenu" {
        for key in ADD_PLAN_STATE_KEYS {
            state::delete_data(ctx, user_id, key).await;
        }
        state::delete_data(ctx, user_id, "selected_panel").await;
        state::set_step(ctx, user_id, "panel").await;
        event
            .edit(tr("admin_plans.menu_prompt", &[]))
            .buttons(plan_main_menu_rows())
            .await?;
    } else if data.starts_with("ManagePlans_") {
        let panel_code = underscore_part(data)?;
        state::set_data(ctx, user_id, "selected_panel_manage", panel_code).await;
        let mut rows = vec![
            vec![InlineButton::inline(
                tr("admin_plans.bulk_update_button", &[]),
                format!("UpdateAllPlans_{panel_code}"),
            )],
            vec![InlineButton::inline(
                tr("admin_plans.plan_list_button", &[]),
                format!("ListPlans_{panel_code}"),
            )],
            vec![InlineButton::inline(
                tr("admin_plans.price_list_button", &[]),
                format!("GetPlansPriceList_{panel_code}"),
            )],
        ];
        let panel = panels_repo::get_panel_by_code(db, int_or_err(panel_code)?).await?;
        if panel
            .as_ref()
            .is_some_and(|panel| panel_display_mode(panel) == "duration_first")
        {
            rows.push(vec![InlineButton::inline(
                tr("admin_plans.duration_buttons_button", &[]),
                format!("ManageDurationButtons_{panel_code}"),
            )]);
        }
        rows.push(vec![InlineButton::inline(
            tr("common.back", &[]),
            "PlanManageSelectPanel",
        )]);
        event
            .edit(tr("admin_plans.choose_option", &[]))
            .buttons(rows)
            .await?;
    } else if data.starts_with("ManageDurationButtons_") {
        let panel_code = int_or_err(underscore_part(data)?)?;
        let active = plans::get_unique_durations(db, panel_code).await;
        if active.is_empty() && get_orphan_duration_values(db, panel_code, None).await.is_empty() {
            event.answer_alert(tr("admin_plans.no_durations", &[])).await?;
            return Ok(());
        }
        edit_duration_view(&event, panel_code).await?;
    } else if data.starts_with("delete_orphan_duration:") {
        let parts: Vec<&str> = data.split(':').collect();
        let panel_code = int_part(&parts, 1)?;
        let duration = int_part(&parts, 2)?;
        let deleted = keyboard_repo::delete_button(db, &duration_keyboard_key(panel_code, duration)).await;
        event
            .answer_alert(if deleted {
                tr("admin_plans.duration_settings_deleted", &[])
            } else {
                tr("admin_plans.record_not_found", &[])
            })
            .await?;
        edit_duration_view(&event, panel_code).await?;
    } else if data.starts_with("CleanupOrphanDurationButtons_") {
        let panel_code = int_or_err(underscore_part(data)?)?;
        let deleted = cleanup_all_orphan_duration_buttons(db, panel_code).await;
        let text = if deleted != 0 {
            tr("admin_plans.orphans_deleted", &[("count", &deleted)])
        } else {
            tr("admin_plans.nothing_to_delete", &[])
        };
        event.answer_alert(text).await?;
        edit_duration_view(&event, panel_code).await?;
    } else if data.starts_with("edit_duration_display:") {
        let parts: Vec<&str> = data.split(':').collect();
        let panel_code = int_part(&parts, 1)?;
        let duration = int_part(&parts, 2)?;
        state::set_data(
            ctx,
            user_id,
            "edit_duration_display_msg_id",
            event.message_id().to_string(),
        )
        .await;
        edit_duration_config(&event, panel_code, duration).await?;
    } else if data.starts_with("duration_btn_edit_text:") {
        let parts: Vec<&str> = data.split(':').collect();
        let panel_code = int_part(&parts, 1)?;
        let duration = int_part(&parts, 2)?;
        let button = keyboard_repo::get_button(db, &duration_keyboard_key(panel_code, duration)).await;
        let current = match button {
            Some(button) if !button.button_text.is_empty() => button.button_text,
            _ => tr("admin_plans.duration_default_text", &[("days", &duration)]),
        };
        state::set_step(
            ctx,
            user_id,
            &format!("edit_duration_display:{panel_code}:{duration}"),
        )
        .await;
        state::set_data(
            ctx,
            user_id,
            "edit_duration_display_msg_id",
            event.message_id().to_string(),
        )
        .await;
        event
            .edit(tr(
                "admin_plans.duration_text_prompt",
                &[("days", &duration), ("text", &current)],
            ))
            .buttons(back_row(format!("edit_duration_display:{panel_code}:{duration}")))
            .html()
            .await?;
    } else if data.starts_with("duration_btn_color:") {
        let parts: Vec<&str> = data.split(':').collect();
        if parts.len() < 4 {
            event.answer_alert(tr("admin_plans.bad_request", &[])).await?;
            return Ok(());
        }
        let panel_code = int_part(&parts, 1)?;
        let duration = int_part(&parts, 2)?;
        let style = parts[3];
        let key = duration_keyboard_key(panel_code, duration);
        ensure_duration_button_record(db, panel_code, duration).await;
        let (button_style, toast) = if style == "none" {
            ("", tr("admin_plans.color_cleared", &[]))
        } else {
            (style, tr("admin_plans.color_saved", &[]))
        };
        keyboard_repo::set_button(
            db,
            &key,
            ButtonUpdate {
                button_style: Some(button_style),
                ..ButtonUpdate::default()
            },
        )
        .await;
        event.answer_text(toast).await?;
        edit_duration_config(&event, panel_code, duration).await?;
    } else if data.starts_with("duration_btn_icon:") {
        let parts: Vec<&str> = data.split(':').collect();
        let panel_code = int_part(&parts, 1)?;
        let duration = int_part(&parts, 2)?;
        state::set_data(ctx, user_id, "duration_btn_panel_code", panel_code.to_string()).await;
        state::set_data(ctx, user_id, "duration_btn_duration", duration.to_string()).await;
        state::set_step(ctx, user_id, "duration_btn_set_icon").await;
        event
            .edit(tr("admin_plans.emoji_id_prompt", &[]))
            .buttons(back_row(format!("edit_duration_display:{panel_code}:{duration}")))
            .await?;
    } else if data.starts_with("duration_btn_icon_clear:") {
        let parts: Vec<&str> = data.split(':').collect();
        let panel_code = int_part(&parts, 1)?;
        let duration = int_part(&parts, 2)?;
        keyboard_repo::set_button(
            db,
            &duration_keyboard_key(panel_code, duration),
            ButtonUpdate {
                clear_icon: true,
                ..ButtonUpdate::default()
            },
        )
        .await;
        event.answer_text(tr("admin_plans.icon_cleared", &[])).await?;
        edit_duration_config(&event, panel_code, duration).await?;
    } else if data.starts_with("duration_btn_display_reset:") {
        let parts: Vec<&str> = data.split(':').collect();
        let panel_code = int_part(&parts, 1)?;
        let duration = int_part(&parts, 2)?;
        keyboard_repo::delete_button(db, &duration_keyboard_key(panel_code, duration)).await;
        event.answer_text(tr("admin_plans.settings_reset", &[])).await?;
        let active = plans::get_unique_durations(db, panel_code).await;
        if !active.contains(&duration) {
            edit_duration_view(&event, panel_code).await?;
        } else {
            event
                .edit(duration_display_config_text(panel_code, duration, None))
                .buttons(create_duration_display_config_submenu(panel_code, duration))
                .await?;
        }
    } else if data.starts_with("PrevPlan:") || data.starts_with("NextPlan:") {
        let parts: Vec<&str> = data.split(':').collect();
        let panel_code = part(&parts, 1)?;
        let mut current_page = int_part(&parts, 2)?;
        let plans = load_plans(ctx, panel_code).await;
        let num_pages = plans.len().div_ceil(10) as i64;
        if data.starts_with("PrevPlan:") && current_page > 1 {
            current_page -= 1;
        } else if data.starts_with("NextPlan:") && current_page < num_pages {
            current_page += 1;
        }
        current_page = current_page.min(num_pages).max(1);
        state::set_data(ctx, user_id, "plan_list_page", current_page.to_string()).await;
        display_plans(ctx, user_id, panel_code, current_page, Some(&event)).await?;
    } else if data.starts_with("plan_info:") {
        let parts: Vec<&str> = data.split(':').collect();
        let plan_id = int_part(&parts, 1)?;
        let current_page = page_part(&parts, 2)?;
        let panel_code = value_text(&state::get_data(ctx, user_id, "selected_panel_manage").await);
        state::set_data(ctx, user_id, "plan_list_page", current_page.to_string()).await;
        display_plan_info(
            ctx,
            PlanInfo {
                plan_id: &plan_id.to_string(),
                user_id,
                panel_code,
                extra_message: None,
                show_edit_buttons: true,
                current_page,
            },
            InfoTarget::Callback(&event),
        )
        .await?;
    } else if data.starts_with("edit_plan_display:") {
        let parts: Vec<&str> = data.split(':').collect();
        let plan_id = int_part(&parts, 1)?;
        let current_page = page_part(&parts, 2)?;
        let Some(plan) = plans::get_plan(db, plan_id).await else {
            event.answer_alert(tr("admin_plans.not_found", &[])).await?;
            return Ok(());
        };
        state::set_data(
            ctx,
            user_id,
            "edit_plan_display_msg_id",
            event.message_id().to_string(),
        )
        .await;
        edit_plan_config(&event, &plan, current_page).await?;
    } else if data.starts_with("plan_btn_edit_text:") {
        let parts: Vec<&str> = data.split(':').collect();
        let plan_id = int_part(&parts, 1)?;
        let current_page = page_part(&parts, 2)?;
        let Some(plan) = plans::get_plan(db, plan_id).await else {
            event.answer_alert(tr("admin_plans.not_found", &[])).await?;
            return Ok(());
        };
        let panel = panels_repo::get_panel_by_code(db, plan.panel_code).await?;
        let current = match plan
            .display_button_text
            .as_deref()
            .filter(|text| !text.is_empty())
        {
            Some(text) => text.to_string(),
            None => {
                let mode = panel
                    .as_ref()
                    .map_or_else(|| "classic".to_string(), panel_display_mode);
                build_default_plan_button_text(&plan, &mode, "buy")
            }
        };
        state::set_step(
            ctx,
            user_id,
            &format!("edit_plan_display:{plan_id}:{current_page}"),
        )
        .await;
        state::set_data(
            ctx,
            user_id,
            "edit_plan_display_msg_id",
            event.message_id().to_string(),
        )
        .await;
        event
            .edit(tr(
                "admin_plans.plan_text_prompt",
                &[("id", &plan_id), ("text", &current)],
            ))
            .buttons(back_row(format!("edit_plan_display:{plan_id}:{current_page}")))
            .html()
            .await?;
    } else if data.starts_with("plan_btn_color:") {
        let parts: Vec<&str> = data.split(':').collect();
        if parts.len() < 4 {
            event.answer_alert(tr("admin_plans.invalid_request", &[])).await?;
            return Ok(());
        }
        let plan_id = int_part(&parts, 1)?;
        let current_page = int_part(&parts, 2)?;
        let style = parts[3];
        if plans::get_plan(db, plan_id).await.is_none() {
            event.answer_alert(tr("admin_plans.not_found", &[])).await?;
            return Ok(());
        }
        let toast = if style == "none" {
            plans::update_plan_display(
                db,
                plan_id,
                PlanDisplayUpdate {
                    button_style: Some(Some(String::new())),
                    ..PlanDisplayUpdate::default()
                },
            )
            .await;
            tr("admin_plans.button_color_cleared", &[])
        } else {
            plans::update_plan_display(
                db,
                plan_id,
                PlanDisplayUpdate {
                    button_style: Some(Some(style.to_string())),
                    ..PlanDisplayUpdate::default()
                },
            )
            .await;
            tr(
                "admin_plans.button_color_changed",
                &[("color", &style_label(Some(style)).unwrap_or(style))],
            )
        };
        event.answer_text(toast).await?;
        let plan = reload_plan(ctx, plan_id).await?;
        edit_plan_config(&event, &plan, current_page).await?;
    } else if data.starts_with("plan_btn_icon:") {
        let parts: Vec<&str> = data.split(':').collect();
        let plan_id = int_part(&parts, 1)?;
        let current_page = page_part(&parts, 2)?;
        state::set_data(ctx, user_id, "plan_btn_plan_id", plan_id.to_string()).await;
        state::set_data(ctx, user_id, "plan_btn_page", current_page.to_string()).await;
        state::set_step(ctx, user_id, "plan_btn_set_icon").await;
        event
            .edit(tr("admin_plans.emoji_document_prompt", &[]))
            .buttons(back_row(format!("edit_plan_display:{plan_id}:{current_page}")))
            .await?;
    } else if data.starts_with("plan_btn_icon_clear:") {
        let parts: Vec<&str> = data.split(':').collect();
        let plan_id = int_part(&parts, 1)?;
        let current_page = page_part(&parts, 2)?;
        if plans::get_plan(db, plan_id).await.is_none() {
            event.answer_alert(tr("admin_plans.not_found", &[])).await?;
            return Ok(());
        }
        plans::update_plan_display(
            db,
            plan_id,
            PlanDisplayUpdate {
                clear_button_icon: true,
                ..PlanDisplayUpdate::default()
            },
        )
        .await;
        event
            .answer_text(tr("admin_plans.button_icon_cleared", &[]))
            .await?;
        let plan = reload_plan(ctx, plan_id).await?;
        edit_plan_config(&event, &plan, current_page).await?;
    } else if data.starts_with("plan_btn_display_reset:") {
        let parts: Vec<&str> = data.split(':').collect();
        let plan_id = int_part(&parts, 1)?;
        let current_page = page_part(&parts, 2)?;
        if plans::reset_plan_display_button(db, plan_id).await {
            event
                .answer_text(tr("admin_plans.plan_display_reset", &[]))
                .await?;
        } else {
            event.answer_alert(tr("admin_plans.reset_failed", &[])).await?;
            return Ok(());
        }
        let plan = reload_plan(ctx, plan_id).await?;
        edit_plan_config(&event, &plan, current_page).await?;
    } else if data.starts_with("BackToPlanList:") {
        let parts: Vec<&str> = data.split(':').collect();
        let panel_code = part(&parts, 1)?;
        let current_page = page_part(&parts, 2)?;
        display_plans(ctx, user_id, panel_code, current_page, Some(&event)).await?;
    } else if data.starts_with("edit_price:") {
        start_field_edit(
            &event,
            data,
            "edit_price",
            &tr("admin_plans.new_price_prompt", &[]),
        )
        .await?;
    } else if data.starts_with("edit_storage:") {
        start_field_edit(
            &event,
            data,
            "edit_storage",
            &tr("admin_plans.new_volume_prompt", &[]),
        )
        .await?;
    } else if data.starts_with("edit_duration:") {
        start_field_edit(
            &event,
            data,
            "edit_duration",
            &tr("admin_plans.new_duration_prompt", &[]),
        )
        .await?;
    } else if data.starts_with("edit_ip_limit:") {
        start_field_edit(
            &event,
            data,
            "edit_ip_limit",
            &tr("admin_plans.new_ip_limit_prompt", &[]),
        )
        .await?;
    } else if data.starts_with("delete_plan:") {
        delete_plan(&event, data).await?;
    } else if data.starts_with("AddPlans_") {
        let panel_code = underscore_part(data)?;
        state::set_data(ctx, user_id, "selected_panel", panel_code).await;
        event
            .edit(tr("admin_plans.choose_type", &[]))
            .buttons(plan_type_rows("PlanAddSelectPanel".to_string()))
            .await?;
    } else if data.starts_with("PlanType_") {
        let plan_type = data.replace("PlanType_", "");
        state::set_data(ctx, user_id, "plan_type", plan_type.as_str()).await;
        if plan_type == "volume" || plan_type == "unlimited_volume" {
            event
                .edit(tr("admin_plans.volume_prompt", &[]))
                .buttons(back_pair("BackToPlanType"))
                .await?;
            state::set_data(
                ctx,
                user_id,
                "addPlan_volume_msg_id",
                event.message_id().to_string(),
            )
            .await;
            state::set_step(ctx, user_id, "addPlan_1").await;
        } else {
            event
                .edit(tr("admin_plans.choose_reset", &[]))
                .buttons(reset_strategy_rows())
                .await?;
        }
    } else if data.starts_with("ResetStrategy_") {
        let reset_strategy = underscore_part(data)?;
        state::set_data(ctx, user_id, "reset_strategy", reset_strategy).await;
        event
            .edit(tr("admin_plans.volume_prompt", &[]))
            .buttons(back_pair("BackToResetStrategy"))
            .await?;
        state::set_data(
            ctx,
            user_id,
            "addPlan_volume_msg_id",
            event.message_id().to_string(),
        )
        .await;
        state::set_step(ctx, user_id, "addPlan_1").await;
    } else if data == "BackToPlanType" {
        let panel_code = state_text(ctx, user_id, "selected_panel").await;
        state::set_step(ctx, user_id, "panel").await;
        for key in ADD_PLAN_STATE_KEYS {
            state::delete_data(ctx, user_id, key).await;
        }
        match panel_code {
            Some(panel_code) => {
                event
                    .edit(tr("admin_plans.choose_type", &[]))
                    .buttons(plan_type_rows(format!("AddPlans_{panel_code}")))
                    .await?;
            }
            None => {
                event
                    .edit(tr("admin_plans.select_panel_to_add", &[]))
                    .buttons(back_row("PlanAddSelectPanel"))
                    .await?;
            }
        }
    } else if data == "BackToResetStrategy" {
        event
            .edit(tr("admin_plans.choose_reset", &[]))
            .buttons(reset_strategy_rows())
            .await?;
    } else if data.starts_with("UpdateAllPlans_") {
        update_all_plans(&event, data).await?;
    } else if data.starts_with("ListPlans_") {
        let panel_code = int_or_err(underscore_part(data)?)?;
        state::set_data(ctx, user_id, "selected_panel_manage", panel_code.to_string()).await;
        state::set_data(ctx, user_id, "plan_list_page", "1").await;
        display_plans(ctx, user_id, &panel_code.to_string(), 1, Some(&event)).await?;
    } else if data.starts_with("GetPlansPriceList_") {
        let panel_code = int_or_err(underscore_part(data)?)?;
        if plans::get_all_plans(db, Some(panel_code), None).await.is_empty() {
            event.answer_alert(tr("admin_plans.no_plans_alert", &[])).await?;
            return Ok(());
        }
        let rows = vec![
            vec![InlineButton::inline(
                tr("admin_plans.sort_by_price_button", &[]),
                format!("SortPlansByPrice_{panel_code}"),
            )],
            vec![InlineButton::inline(
                tr("admin_plans.sort_by_time_button", &[]),
                format!("SortPlansByTime_{panel_code}"),
            )],
            vec![InlineButton::inline(
                tr("admin_plans.sort_by_volume_button", &[]),
                format!("SortPlansByVolume_{panel_code}"),
            )],
            vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("ManagePlans_{panel_code}"),
            )],
        ];
        event
            .edit(tr("admin_plans.choose_sort", &[]))
            .buttons(rows)
            .await?;
    } else if data.starts_with("SortPlansByPrice_") {
        let panel_code = int_or_err(underscore_part(data)?)?;
        sorted_price_list(
            &event,
            panel_code,
            tr("admin_plans.prices_by_price", &[]),
            |plans| plans.sort_by(|a, b| a.price.total_cmp(&b.price)),
        )
        .await?;
    } else if data.starts_with("SortPlansByTime_") {
        let panel_code = int_or_err(underscore_part(data)?)?;
        sorted_price_list(
            &event,
            panel_code,
            tr("admin_plans.prices_by_time", &[]),
            |plans| plans.sort_by_key(|plan| plan.duration),
        )
        .await?;
    } else if data.starts_with("SortPlansByVolume_") {
        let panel_code = int_or_err(underscore_part(data)?)?;
        sorted_price_list(
            &event,
            panel_code,
            tr("admin_plans.prices_by_volume", &[]),
            sort_by_storage,
        )
        .await?;
    } else if data == "DataCancelPlans" {
        let _ = ctx.tg.delete_messages(user_id, &[event.message_id()], true).await;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
    } else if data == "CancelBulkUpdatePlans" {
        let panel_code = state_text(ctx, user_id, "bulk_update_plans_panel_code").await;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        event.answer_alert(tr("admin_plans.bulk_cancelled", &[])).await?;
        match panel_code {
            Some(panel_code) => {
                let rows = vec![
                    vec![InlineButton::inline(
                        tr("admin_plans.bulk_update_button", &[]),
                        format!("UpdateAllPlans_{panel_code}"),
                    )],
                    vec![InlineButton::inline(
                        tr("admin_plans.plan_list_button", &[]),
                        format!("ListPlans_{panel_code}"),
                    )],
                    vec![InlineButton::inline(
                        tr("common.back", &[]),
                        "PlanManageSelectPanel",
                    )],
                ];
                event
                    .edit(tr("admin_plans.cancelled_menu", &[]))
                    .buttons(rows)
                    .await?;
            }
            None => event.edit(tr("admin_plans.cancelled", &[])).await?,
        }
    } else if data == "BackToVolumeInput" {
        state::set_step(ctx, user_id, "addPlan_1").await;
        state::delete_data(ctx, user_id, "addPlanTime").await;
        state::delete_data(ctx, user_id, "addPlanPrice").await;
        event
            .edit(tr("admin_plans.volume_prompt", &[]))
            .buttons(back_pair("BackToPlanType"))
            .await?;
    } else if data == "BackToTimeInput" {
        state::set_step(ctx, user_id, "addPlan_2").await;
        state::delete_data(ctx, user_id, "addPlanPrice").await;
        let hajm = state_text(ctx, user_id, "addPlanHajm").await;
        let hajm_text = amount_text(hajm.as_deref(), 0)?;
        let text = tr("admin_plans.days_prompt_again", &[("volume", &hajm_text)]);
        edit_or_send(
            ctx,
            user_id,
            "addPlan_time_msg_id",
            &text,
            back_pair("BackToVolumeInput"),
        )
        .await?;
    } else if data == "BackToPriceInput" {
        state::set_step(ctx, user_id, "addPlan_3").await;
        let hajm = state_text(ctx, user_id, "addPlanHajm").await;
        let time_days = state_text(ctx, user_id, "addPlanTime").await;
        let hajm_text = amount_text(hajm.as_deref(), 0)?;
        let time_text = amount_text(time_days.as_deref(), 1)?;
        let text = tr(
            "admin_plans.price_prompt",
            &[("volume", &hajm_text), ("duration", &time_text)],
        );
        edit_or_send(
            ctx,
            user_id,
            "addPlan_price_msg_id",
            &text,
            back_pair("BackToTimeInput"),
        )
        .await?;
    } else if data == "BackToIPLimitInput" {
        state::set_step(ctx, user_id, "addPlan_4").await;
        let hajm = state_text(ctx, user_id, "addPlanHajm").await;
        let time_days = state_text(ctx, user_id, "addPlanTime").await;
        let price = state_text(ctx, user_id, "addPlanPrice").await;
        let hajm_text = amount_text(hajm.as_deref(), 0)?;
        let time_text = amount_text(time_days.as_deref(), 1)?;
        let price_text = amount_text(price.as_deref(), 2)?;
        let text = tr(
            "admin_plans.ip_limit_prompt",
            &[
                ("volume", &hajm_text),
                ("duration", &time_text),
                ("price", &price_text),
            ],
        );
        edit_or_send(
            ctx,
            user_id,
            "addPlan_ip_limit_msg_id",
            &text,
            back_pair("BackToPriceInput"),
        )
        .await?;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().func_sync(|event| event.bot().is_admin(event.sender_id())),
        bot_is_offline(inline_callback),
    )?;
    Ok(())
}
