use pgb_core::i18n::tr;
use pgb_domain::repo::discount_codes::{
    delete_discount_code, extend_discount, get_all_discount_codes, reset_times_used, update_discount_fields,
};
use pgb_domain::repo::user;
use pgb_services::billing::sticky_discount::clear_sticky_for_code;

use super::keyboards::{
    self, BACK_TO_ADMIN_PANEL, BACK_TO_DISCOUNT_LIST, BACK_TO_DISCOUNT_MENU, CREATE_BACK_DAYS,
    CREATE_BACK_FROM_DAYS, CREATE_BACK_FROM_PERCENT, CREATE_BACK_LIMIT, CREATE_BACK_PERCENT,
    CREATE_BACK_USER_LIMIT, DISCOUNT_CREATE, DISCOUNT_LIST, DISCOUNT_STATS, back_row,
};
use super::service::{
    Target, ask_percent, ask_user_limit, clear_discount_creation_data, create_discount_from_state,
    format_deleted_discount, is_public_draft, not_found_buttons, show_discount_codes, show_discount_info,
    show_discount_stats, show_main_menu,
};
use super::states::{DISCOUNT_INFO_STEPS, DISCOUNT_PER_PAGE};
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult, stop_propagation};
use crate::keyboards::markup::InlineButton;
use crate::plugins::PluginContext;
use crate::plugins::admin::admin_home::edit_to_admin_home;
use crate::shared::utils::pytext::{py_int_text, state_value_text};
use crate::state;

const STATIC_CALLBACKS: [&str; 17] = [
    BACK_TO_DISCOUNT_MENU,
    BACK_TO_DISCOUNT_LIST,
    DISCOUNT_LIST,
    DISCOUNT_CREATE,
    DISCOUNT_STATS,
    BACK_TO_ADMIN_PANEL,
    CREATE_BACK_FROM_DAYS,
    CREATE_BACK_DAYS,
    CREATE_BACK_LIMIT,
    CREATE_BACK_USER_LIMIT,
    CREATE_BACK_FROM_PERCENT,
    CREATE_BACK_PERCENT,
    "discount_info_back",
    "discount_create_back_type_from_user",
    "discount_type_public",
    "discount_type_private",
    "discount_custom_start",
];

const PREFIX_CALLBACKS: [&str; 25] = [
    "discount_hours_",
    "discount_days_",
    "discount_limit_",
    "discount_userlimit_",
    "discount_percent_",
    "edit_discount_percent_",
    "edit_discount_limit_",
    "edit_discount_userlimit_",
    "EditDiscCode:",
    "EditDiscPercent:",
    "EditDiscLimit:",
    "EditDiscUserLimit:",
    "ResetDiscUsage:",
    "EditDiscUser:",
    "SetDiscPublic:",
    "SetDiscPrivate:",
    "ExtendDiscountMenu:",
    "ExtendDiscSec:",
    "ExtendDiscountCustom:",
    "discount_info:",
    "ExtendDiscount:",
    "DeleteDiscount:",
    "BackToTakhfifList",
    "PrevDiscount:",
    "NextDiscount:",
];

fn discount_callback_filter(event: &CallbackEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) {
        return false;
    }
    let data = event.data_str();
    STATIC_CALLBACKS.contains(&data.as_str())
        || PREFIX_CALLBACKS.iter().any(|prefix| data.starts_with(prefix))
}

fn int_or_err(text: &str) -> anyhow::Result<i64> {
    py_int_text(text).ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {text:?}"))
}

fn split_int(data: &str, sep: char, index: usize) -> anyhow::Result<i64> {
    let part = data
        .split(sep)
        .nth(index)
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))?;
    int_or_err(part)
}

fn back_type_button() -> Vec<Vec<InlineButton>> {
    vec![vec![InlineButton::inline(
        tr("common.back", &[]),
        "discount_create_back_type_from_user",
    )]]
}

fn back_info_button() -> Vec<Vec<InlineButton>> {
    vec![vec![InlineButton::inline(
        tr("common.back", &[]),
        "discount_info_back",
    )]]
}

async fn show_days_menu(event: &CallbackEvent) -> HandlerResult {
    event
        .edit(tr("admin_discounts.choose_duration", &[]))
        .buttons(keyboards::days_buttons())
        .await?;
    state::set_step(event.ctx(), event.sender_id(), "discount_days").await;
    Ok(())
}

async fn show_limit_menu(event: &CallbackEvent) -> HandlerResult {
    event
        .edit(tr("admin_discounts.choose_limit", &[]))
        .buttons(keyboards::limit_buttons())
        .await?;
    state::set_step(event.ctx(), event.sender_id(), "discount_limit").await;
    Ok(())
}

async fn show_type_menu(event: &CallbackEvent) -> HandlerResult {
    event
        .edit(tr("admin_discounts.choose_type", &[]))
        .buttons(keyboards::create_type_buttons())
        .await?;
    state::set_step(event.ctx(), event.sender_id(), "discount_type").await;
    Ok(())
}

async fn ask_private_user(event: &CallbackEvent) -> HandlerResult {
    event
        .edit(tr("admin_discounts.user_id_prompt", &[]))
        .buttons(back_type_button())
        .await?;
    state::set_step(event.ctx(), event.sender_id(), "discount_user").await;
    Ok(())
}

async fn set_page(event: &CallbackEvent, page: i64) -> HandlerResult {
    user::update_user(
        &event.ctx().app.db,
        event.sender_id(),
        vec![("page", page.into())],
    )
    .await?;
    Ok(())
}

async fn callback_discount_admin(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let data = event.data_str();
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();
    let in_info_steps = DISCOUNT_INFO_STEPS.contains(&step.as_str());
    let edit_code = || async { state_value_text(&state::get_data(ctx, user_id, "discount_edit_code").await) };

    if data == BACK_TO_ADMIN_PANEL {
        edit_to_admin_home(&event).await?;
        return stop_propagation();
    }

    if data == BACK_TO_DISCOUNT_MENU {
        clear_discount_creation_data(ctx, user_id).await;
        state::set_step(ctx, user_id, "takhfif_select").await;
        show_main_menu(Target::Edit(&event)).await?;
        return stop_propagation();
    }

    if data == DISCOUNT_LIST {
        set_page(&event, 1).await?;
        state::set_step(ctx, user_id, "takhfif_select").await;
        show_discount_codes(ctx, user_id, 1, DISCOUNT_PER_PAGE, Some(&event)).await?;
        return stop_propagation();
    }

    if data == DISCOUNT_CREATE {
        clear_discount_creation_data(ctx, user_id).await;
        show_type_menu(&event).await?;
        return stop_propagation();
    }

    if data == DISCOUNT_STATS {
        state::set_step(ctx, user_id, "takhfif_select").await;
        show_discount_stats(&event).await?;
        return stop_propagation();
    }

    if data == "discount_create_back_type_from_user" {
        show_type_menu(&event).await?;
        return stop_propagation();
    }

    if data == CREATE_BACK_DAYS {
        show_days_menu(&event).await?;
        return stop_propagation();
    }

    if data == CREATE_BACK_LIMIT {
        show_limit_menu(&event).await?;
        return stop_propagation();
    }

    if data == CREATE_BACK_USER_LIMIT {
        ask_user_limit(Target::Edit(&event), user_id).await?;
        return stop_propagation();
    }

    if data == CREATE_BACK_PERCENT {
        ask_percent(Target::Edit(&event), user_id).await?;
        return stop_propagation();
    }

    if data == CREATE_BACK_FROM_PERCENT {
        if is_public_draft(ctx, user_id).await {
            ask_user_limit(Target::Edit(&event), user_id).await?;
        } else {
            show_limit_menu(&event).await?;
        }
        return stop_propagation();
    }

    if data == CREATE_BACK_FROM_DAYS {
        let is_public = state_value_text(&state::get_data(ctx, user_id, "discount_is_public").await);
        if is_public.as_deref() == Some("False") {
            ask_private_user(&event).await?;
        } else {
            show_type_menu(&event).await?;
        }
        return stop_propagation();
    }

    if data == "discount_type_public" && step == "discount_type" {
        state::set_data(ctx, user_id, "discount_is_public", "True").await;
        show_days_menu(&event).await?;
        return stop_propagation();
    }

    if data == "discount_type_private" && step == "discount_type" {
        state::set_data(ctx, user_id, "discount_is_public", "False").await;
        ask_private_user(&event).await?;
        return stop_propagation();
    }

    if data == "discount_custom_start" && step == "discount_type" {
        event
            .edit(tr("admin_discounts.code_prompt", &[]))
            .buttons(back_type_button())
            .await?;
        state::set_step(ctx, user_id, "discount_code_input").await;
        return stop_propagation();
    }

    if data.starts_with("discount_hours_") && step == "discount_days" {
        let hours = split_int(&data, '_', 2)?;
        state::set_data(ctx, user_id, "discount_expiration_seconds", hours * 3600).await;
        show_limit_menu(&event).await?;
        return stop_propagation();
    }

    if data.starts_with("discount_days_") && step == "discount_days" {
        if data == "discount_days_custom" {
            event
                .edit(tr("admin_discounts.duration_prompt", &[]))
                .buttons(vec![back_row(CREATE_BACK_DAYS)])
                .await?;
            state::set_step(ctx, user_id, "discount_days_custom").await;
            return stop_propagation();
        }
        let days = split_int(&data, '_', 2)?;
        state::set_data(ctx, user_id, "discount_expiration_seconds", days * 86400).await;
        show_limit_menu(&event).await?;
        return stop_propagation();
    }

    if data.starts_with("discount_limit_") && step == "discount_limit" {
        if data == "discount_limit_custom" {
            event
                .edit(tr("admin_discounts.limit_prompt", &[]))
                .buttons(vec![back_row(CREATE_BACK_LIMIT)])
                .await?;
            state::set_step(ctx, user_id, "discount_limit_custom").await;
            return stop_propagation();
        }
        let limit = split_int(&data, '_', 2)?;
        state::set_data(ctx, user_id, "discount_limit", limit).await;
        if is_public_draft(ctx, user_id).await {
            ask_user_limit(Target::Edit(&event), user_id).await?;
        } else {
            ask_percent(Target::Edit(&event), user_id).await?;
        }
        return stop_propagation();
    }

    if data.starts_with("discount_userlimit_") && step == "discount_user_limit" {
        if data == "discount_userlimit_custom" {
            event
                .edit(tr("admin_discounts.new_user_limit_prompt", &[]))
                .buttons(vec![back_row(CREATE_BACK_USER_LIMIT)])
                .await?;
            state::set_step(ctx, user_id, "discount_user_limit_custom").await;
            return stop_propagation();
        }
        let limit = split_int(&data, '_', 2)?;
        state::set_data(ctx, user_id, "discount_user_limit", limit).await;
        ask_percent(Target::Edit(&event), user_id).await?;
        return stop_propagation();
    }

    if data.starts_with("discount_percent_") && step == "discount_percent" {
        if data == "discount_percent_custom" {
            event
                .edit(tr("admin_discounts.percent_prompt", &[]))
                .buttons(vec![back_row(CREATE_BACK_PERCENT)])
                .await?;
            state::set_step(ctx, user_id, "discount_percent_custom").await;
            return stop_propagation();
        }
        let percent = split_int(&data, '_', 2)?;
        create_discount_from_state(Target::Edit(&event), user_id, percent).await?;
        return stop_propagation();
    }

    if data.starts_with("discount_info:") && in_info_steps {
        let parts: Vec<&str> = data.split(':').collect();
        let code = parts.get(1).copied().unwrap_or_default().to_string();
        let current_page = match parts.get(2) {
            Some(raw) => int_or_err(raw)?,
            None => 1,
        };
        set_page(&event, current_page).await?;
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        state::set_step(ctx, user_id, "discount_info_view").await;
        show_discount_info(Target::Edit(&event), &code).await?;
        return stop_propagation();
    }

    if data == "discount_info_back" {
        if let Some(code) = edit_code().await {
            state::set_step(ctx, user_id, "discount_info_view").await;
            show_discount_info(Target::Edit(&event), &code).await?;
        }
        return stop_propagation();
    }

    if data.starts_with("EditDiscCode:") && step == "discount_info_view" {
        let code = data.replace("EditDiscCode:", "");
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        event
            .edit(tr("admin_discounts.new_code_prompt", &[]))
            .buttons(back_info_button())
            .await?;
        state::set_step(ctx, user_id, "discount_edit_code").await;
        return stop_propagation();
    }

    if data.starts_with("EditDiscPercent:") && step == "discount_info_view" {
        let code = data.replace("EditDiscPercent:", "");
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        event
            .edit(tr("admin_discounts.choose_new_percent", &[]))
            .buttons(keyboards::edit_percent_buttons())
            .await?;
        state::set_step(ctx, user_id, "discount_edit_percent").await;
        return stop_propagation();
    }

    if data.starts_with("edit_discount_percent_") && step == "discount_edit_percent" {
        let Some(code) = edit_code().await else {
            return stop_propagation();
        };
        if data == "edit_discount_percent_custom" {
            event
                .edit(tr("admin_discounts.new_percent_prompt", &[]))
                .buttons(back_info_button())
                .await?;
            state::set_step(ctx, user_id, "discount_edit_percent_custom").await;
            return stop_propagation();
        }
        let percent = split_int(&data, '_', 3)?;
        update_discount_fields(&ctx.app.db, &code, vec![("discount_percentage", percent.into())]).await;
        state::set_step(ctx, user_id, "discount_info_view").await;
        show_discount_info(Target::Edit(&event), &code).await?;
        return stop_propagation();
    }

    if data.starts_with("EditDiscLimit:") && step == "discount_info_view" {
        let code = data.replace("EditDiscLimit:", "");
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        event
            .edit(tr("admin_discounts.choose_new_limit", &[]))
            .buttons(keyboards::edit_limit_buttons())
            .await?;
        state::set_step(ctx, user_id, "discount_edit_limit").await;
        return stop_propagation();
    }

    if data.starts_with("edit_discount_limit_") && step == "discount_edit_limit" {
        let Some(code) = edit_code().await else {
            return stop_propagation();
        };
        if data == "edit_discount_limit_custom" {
            event
                .edit(tr("admin_discounts.new_limit_prompt", &[]))
                .buttons(back_info_button())
                .await?;
            state::set_step(ctx, user_id, "discount_edit_limit_custom").await;
            return stop_propagation();
        }
        let limit = split_int(&data, '_', 3)?;
        update_discount_fields(&ctx.app.db, &code, vec![("usage_limit", limit.into())]).await;
        state::set_step(ctx, user_id, "discount_info_view").await;
        show_discount_info(Target::Edit(&event), &code).await?;
        return stop_propagation();
    }

    if data.starts_with("EditDiscUserLimit:") && step == "discount_info_view" {
        let code = data.replace("EditDiscUserLimit:", "");
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        event
            .edit(tr("admin_discounts.choose_new_user_limit", &[]))
            .buttons(keyboards::edit_user_limit_buttons())
            .await?;
        state::set_step(ctx, user_id, "discount_edit_user_limit").await;
        return stop_propagation();
    }

    if data.starts_with("edit_discount_userlimit_") && step == "discount_edit_user_limit" {
        let Some(code) = edit_code().await else {
            return stop_propagation();
        };
        if data == "edit_discount_userlimit_custom" {
            event
                .edit(tr("admin_discounts.new_user_limit_prompt", &[]))
                .buttons(back_info_button())
                .await?;
            state::set_step(ctx, user_id, "discount_edit_user_limit_custom").await;
            return stop_propagation();
        }
        let limit = Some(split_int(&data, '_', 3)?).filter(|limit| *limit > 0);
        update_discount_fields(&ctx.app.db, &code, vec![("per_user_limit", limit.into())]).await;
        state::set_step(ctx, user_id, "discount_info_view").await;
        show_discount_info(Target::Edit(&event), &code).await?;
        return stop_propagation();
    }

    if data.starts_with("ResetDiscUsage:") && step == "discount_info_view" {
        let code = data.replace("ResetDiscUsage:", "");
        reset_times_used(&ctx.app.db, &code).await;
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        show_discount_info(Target::Edit(&event), &code).await?;
        return stop_propagation();
    }

    if data.starts_with("SetDiscPublic:") && step == "discount_info_view" {
        let code = data.replace("SetDiscPublic:", "");
        update_discount_fields(
            &ctx.app.db,
            &code,
            vec![("user_id", None::<i64>.into()), ("is_public", true.into())],
        )
        .await;
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        show_discount_info(Target::Edit(&event), &code).await?;
        return stop_propagation();
    }

    if data.starts_with("SetDiscPrivate:") && step == "discount_info_view" {
        let code = data.replace("SetDiscPrivate:", "");
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        event
            .edit(tr("admin_discounts.private_user_prompt", &[]))
            .buttons(back_info_button())
            .await?;
        state::set_step(ctx, user_id, "discount_edit_user").await;
        return stop_propagation();
    }

    if data.starts_with("EditDiscUser:") && step == "discount_info_view" {
        let code = data.replace("EditDiscUser:", "");
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        event
            .edit(tr("admin_discounts.new_user_prompt", &[]))
            .buttons(back_info_button())
            .await?;
        state::set_step(ctx, user_id, "discount_edit_user").await;
        return stop_propagation();
    }

    if data.starts_with("ExtendDiscountMenu:") {
        let code = data.replace("ExtendDiscountMenu:", "");
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        state::set_step(ctx, user_id, "discount_info_view").await;
        event
            .edit(tr("admin_discounts.choose_extension", &[]))
            .buttons(keyboards::extend_buttons(&code))
            .await?;
        return stop_propagation();
    }

    if let Some(payload) = data.strip_prefix("ExtendDiscSec:") {
        let (code, seconds) = payload
            .rsplit_once(':')
            .ok_or_else(|| anyhow::anyhow!("not enough values to unpack (expected 2, got 1)"))?;
        if extend_discount(&ctx.app.db, code, int_or_err(seconds)?).await {
            state::set_data(ctx, user_id, "discount_edit_code", code).await;
            state::set_step(ctx, user_id, "discount_info_view").await;
            show_discount_info(Target::Edit(&event), code).await?;
        }
        return stop_propagation();
    }

    if data.starts_with("ExtendDiscountCustom:") {
        let code = data.replace("ExtendDiscountCustom:", "");
        state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
        event
            .edit(tr("admin_discounts.extension_prompt", &[]))
            .buttons(vec![vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("ExtendDiscountMenu:{code}"),
            )]])
            .await?;
        state::set_step(ctx, user_id, "discount_extend_custom").await;
        return stop_propagation();
    }

    if data.starts_with("ExtendDiscount:") && in_info_steps {
        let code = data.replace("ExtendDiscount:", "");
        if extend_discount(&ctx.app.db, &code, 86400 * 30).await {
            state::set_data(ctx, user_id, "discount_edit_code", code.as_str()).await;
            state::set_step(ctx, user_id, "discount_info_view").await;
            show_discount_info(Target::Edit(&event), &code).await?;
        }
        return stop_propagation();
    }

    if data.starts_with("DeleteDiscount:") && in_info_steps {
        let code = data.replace("DeleteDiscount:", "");
        match delete_discount_code(&ctx.app.db, &code).await {
            Ok(discount) => {
                clear_sticky_for_code(ctx, &discount.code).await;
                event
                    .edit(format_deleted_discount(&discount))
                    .html()
                    .buttons(vec![
                        vec![InlineButton::inline(
                            tr(
                                "admin_discounts.deleted",
                                &[("code", &discount.code.to_uppercase())],
                            ),
                            "none",
                        )],
                        vec![InlineButton::inline(
                            tr("admin_discounts.back_to_list_plain", &[]),
                            BACK_TO_DISCOUNT_LIST,
                        )],
                    ])
                    .await?;
            }
            Err(_) => {
                event
                    .edit(tr("admin_discounts.not_found", &[]))
                    .buttons(not_found_buttons())
                    .await?;
            }
        }
        state::set_step(ctx, user_id, "takhfif_select").await;
        return stop_propagation();
    }

    if data.starts_with("BackToTakhfifList") {
        let page = user::read_user(&ctx.app.db, user_id)
            .await?
            .and_then(|account| account.page)
            .filter(|page| *page != 0)
            .unwrap_or(1);
        clear_discount_creation_data(ctx, user_id).await;
        state::set_step(ctx, user_id, "takhfif_select").await;
        show_discount_codes(ctx, user_id, page, DISCOUNT_PER_PAGE, Some(&event)).await?;
        return stop_propagation();
    }

    if data.starts_with("PrevDiscount:") || data.starts_with("NextDiscount:") {
        let mut current_page = split_int(&data, ':', 1)?;
        let total_codes = get_all_discount_codes(&ctx.app.db).await.len() as i64;
        let per_page = DISCOUNT_PER_PAGE;
        let num_pages = ((total_codes + per_page - 1) / per_page).max(1);
        if data.starts_with("PrevDiscount:") && current_page > 1 {
            current_page -= 1;
        } else if data.starts_with("NextDiscount:") && current_page < num_pages {
            current_page += 1;
        }
        let current_page = current_page.clamp(1, num_pages);
        set_page(&event, current_page).await?;
        state::set_step(ctx, user_id, "takhfif_select").await;
        if let Err(err) = show_discount_codes(ctx, user_id, current_page, per_page, Some(&event)).await {
            tracing::error!("Error in discount codes pagination: {err}");
        }
        return stop_propagation();
    }

    stop_propagation()
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().func_sync(discount_callback_filter),
        callback_discount_admin,
    )?;
    Ok(())
}
