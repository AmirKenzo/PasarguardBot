use pgb_core::i18n::{is_text, tr};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::discount_codes::{
    MAX_USES, extend_discount, rename_discount_code, update_discount_fields,
};
use pgb_services::billing::sticky_discount::clear_sticky_for_code;

use super::keyboards::{
    self, CREATE_BACK_DAYS, CREATE_BACK_LIMIT, CREATE_BACK_PERCENT, CREATE_BACK_USER_LIMIT, back_row,
};
use super::service::{
    Target, ask_percent, ask_user_limit, create_discount_from_state, format_duration, is_public_draft,
    parse_duration_input, show_discount_info, show_main_menu,
};
use super::states::DISCOUNT_ADMIN_STEPS;
use crate::framework::{EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation};
use crate::keyboards::markup::InlineButton;
use crate::plugins::PluginContext;
use crate::shared::utils::pytext::{digits_to_i64, py_isdigit, state_value_text};
use crate::state;

async fn discount_admin_message_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) {
        return false;
    }
    if is_text("admin_menu.discounts", py_strip(event.text())) {
        return true;
    }
    state::get_step(event.ctx(), event.sender_id())
        .await
        .is_some_and(|step| DISCOUNT_ADMIN_STEPS.contains(&step.as_str()))
}

async fn edit_code(event: &MessageEvent) -> Option<String> {
    state_value_text(&state::get_data(event.ctx(), event.sender_id(), "discount_edit_code").await)
}

fn uses_from_text(text: &str) -> Option<i64> {
    digits_to_i64(text).filter(|uses| (1..=MAX_USES).contains(uses))
}

fn uses_range_text() -> String {
    tr("admin_discounts.uses_range", &[("max", &MAX_USES)])
}

async fn message_handler_discount_admin(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let msg = py_strip(event.text()).to_string();
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();
    let is_digit = py_isdigit(&msg);

    if is_text("admin_menu.discounts", &msg) {
        show_main_menu(Target::Respond(&event)).await?;
        state::set_step(ctx, user_id, "takhfif_select").await;
        return stop_propagation();
    }

    if step == "discount_user" {
        match digits_to_i64(&msg) {
            Some(target) if is_digit => {
                state::set_data(ctx, user_id, "discount_user_id", target).await;
                event
                    .respond(tr("admin_discounts.choose_duration", &[]))
                    .buttons(keyboards::days_buttons())
                    .await?;
                state::set_step(ctx, user_id, "discount_days").await;
            }
            _ => {
                event
                    .respond(tr("admin_discounts.digits_only", &[]))
                    .buttons(vec![vec![InlineButton::inline(
                        tr("common.back", &[]),
                        "discount_create_back_type_from_user",
                    )]])
                    .await?;
            }
        }
        return stop_propagation();
    }

    if step == "discount_code_input" {
        state::set_data(
            ctx,
            user_id,
            "discount_manual_code",
            py_strip(&msg).to_uppercase(),
        )
        .await;
        event
            .respond(tr("admin_discounts.choose_type", &[]))
            .buttons(keyboards::create_type_buttons())
            .await?;
        state::set_step(ctx, user_id, "discount_type").await;
        return stop_propagation();
    }

    if step == "discount_days_custom" {
        let seconds = parse_duration_input(&msg).filter(|seconds| *seconds > 0);
        let Some(seconds) = seconds else {
            event
                .respond(tr("admin_discounts.duration_invalid", &[]))
                .buttons(vec![back_row(CREATE_BACK_DAYS)])
                .await?;
            return stop_propagation();
        };
        state::set_data(ctx, user_id, "discount_expiration_seconds", seconds).await;
        event
            .respond(tr("admin_discounts.choose_limit", &[]))
            .buttons(keyboards::limit_buttons())
            .await?;
        state::set_step(ctx, user_id, "discount_limit").await;
        return stop_propagation();
    }

    if step == "discount_limit_custom" {
        match uses_from_text(&msg) {
            Some(limit) => {
                state::set_data(ctx, user_id, "discount_limit", limit).await;
                if is_public_draft(ctx, user_id).await {
                    ask_user_limit(Target::Respond(&event), user_id).await?;
                } else {
                    ask_percent(Target::Respond(&event), user_id).await?;
                }
            }
            None => {
                event
                    .respond(uses_range_text())
                    .buttons(vec![back_row(CREATE_BACK_LIMIT)])
                    .await?;
            }
        }
        return stop_propagation();
    }

    if step == "discount_user_limit_custom" {
        match uses_from_text(&msg) {
            Some(limit) => {
                state::set_data(ctx, user_id, "discount_user_limit", limit).await;
                ask_percent(Target::Respond(&event), user_id).await?;
            }
            None => {
                event
                    .respond(uses_range_text())
                    .buttons(vec![back_row(CREATE_BACK_USER_LIMIT)])
                    .await?;
            }
        }
        return stop_propagation();
    }

    if step == "discount_percent_custom" {
        match digits_to_i64(&msg) {
            Some(percent) if is_digit => {
                if !(1..=100).contains(&percent) {
                    event
                        .respond(tr("admin_discounts.percent_range", &[]))
                        .buttons(vec![back_row(CREATE_BACK_PERCENT)])
                        .await?;
                    return stop_propagation();
                }
                create_discount_from_state(Target::Respond(&event), user_id, percent).await?;
            }
            _ => {
                event
                    .respond(tr("admin_discounts.digits_only", &[]))
                    .buttons(vec![back_row(CREATE_BACK_PERCENT)])
                    .await?;
            }
        }
        return stop_propagation();
    }

    if step == "discount_edit_code" {
        let Some(old_code) = edit_code(&event).await else {
            return stop_propagation();
        };
        match rename_discount_code(&ctx.app.db, &old_code, &msg).await {
            Ok(result) => {
                clear_sticky_for_code(ctx, &old_code).await;
                state::set_data(ctx, user_id, "discount_edit_code", result.as_str()).await;
                state::set_step(ctx, user_id, "discount_info_view").await;
                event
                    .respond(tr("admin_discounts.code_changed", &[("code", &result)]))
                    .await?;
                show_discount_info(Target::Respond(&event), &result).await?;
            }
            Err(result) => {
                event.respond(format!("❌ {result}")).await?;
            }
        }
        return stop_propagation();
    }

    if step == "discount_edit_user" {
        let code = edit_code(&event).await;
        let (Some(code), Some(target)) = (code, digits_to_i64(&msg).filter(|_| is_digit)) else {
            event
                .respond(tr("admin_discounts.user_id_digits_only", &[]))
                .buttons(vec![vec![InlineButton::inline(
                    tr("common.back", &[]),
                    "discount_info_back",
                )]])
                .await?;
            return stop_propagation();
        };
        let fields = if target == 0 {
            vec![("user_id", None::<i64>.into()), ("is_public", true.into())]
        } else {
            vec![("user_id", target.into()), ("is_public", false.into())]
        };
        if update_discount_fields(&ctx.app.db, &code, fields).await {
            state::set_step(ctx, user_id, "discount_info_view").await;
            event.respond(tr("admin_discounts.user_changed", &[])).await?;
            show_discount_info(Target::Respond(&event), &code).await?;
        } else {
            event
                .respond(tr("admin_discounts.user_change_failed", &[]))
                .await?;
        }
        return stop_propagation();
    }

    if step == "discount_edit_percent_custom" && is_digit {
        let code = edit_code(&event).await;
        let percent = digits_to_i64(&msg).unwrap_or(0);
        let Some(code) = code.filter(|_| (1..=100).contains(&percent)) else {
            event.respond(tr("admin_discounts.percent_range", &[])).await?;
            return stop_propagation();
        };
        update_discount_fields(&ctx.app.db, &code, vec![("discount_percentage", percent.into())]).await;
        state::set_step(ctx, user_id, "discount_info_view").await;
        event
            .respond(tr("admin_discounts.percent_changed", &[("percent", &percent)]))
            .await?;
        show_discount_info(Target::Respond(&event), &code).await?;
        return stop_propagation();
    }

    let edited_limit = match step.as_str() {
        "discount_edit_limit_custom" => Some(("usage_limit", "admin_discounts.limit_changed")),
        "discount_edit_user_limit_custom" => Some(("per_user_limit", "admin_discounts.user_limit_changed")),
        _ => None,
    };
    if let Some((column, changed_key)) = edited_limit
        && is_digit
    {
        let Some(code) = edit_code(&event).await else {
            return stop_propagation();
        };
        let Some(limit) = uses_from_text(&msg) else {
            event.respond(uses_range_text()).await?;
            return stop_propagation();
        };
        if update_discount_fields(&ctx.app.db, &code, vec![(column, limit.into())]).await {
            state::set_step(ctx, user_id, "discount_info_view").await;
            event.respond(tr(changed_key, &[("limit", &limit)])).await?;
            show_discount_info(Target::Respond(&event), &code).await?;
        } else {
            event
                .respond(tr("admin_discounts.limit_change_failed", &[]))
                .await?;
        }
        return stop_propagation();
    }

    if step == "discount_extend_custom" {
        let code = edit_code(&event).await;
        let seconds = parse_duration_input(&msg).filter(|seconds| *seconds > 0);
        let (Some(code), Some(seconds)) = (code.clone(), seconds) else {
            let builder = event.respond(tr("admin_discounts.extend_duration_invalid", &[]));
            match code {
                Some(code) => {
                    builder
                        .buttons(vec![vec![InlineButton::inline(
                            tr("common.back", &[]),
                            format!("ExtendDiscountMenu:{code}"),
                        )]])
                        .await?
                }
                None => builder.await?,
            };
            return stop_propagation();
        };
        if extend_discount(&ctx.app.db, &code, seconds).await {
            state::set_step(ctx, user_id, "discount_info_view").await;
            let duration = format_duration(seconds);
            event
                .respond(tr("admin_discounts.extended", &[("duration", &duration)]))
                .await?;
            show_discount_info(Target::Respond(&event), &code).await?;
        } else {
            event.respond(tr("admin_discounts.extend_failed", &[])).await?;
        }
        return stop_propagation();
    }

    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(discount_admin_message_filter),
        message_handler_discount_admin,
    )?;
    Ok(())
}
