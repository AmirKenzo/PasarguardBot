use pgb_core::i18n::tr;
use pgb_domain::pyfmt::{float_repr, fmt_int_commas, py_int};
use pgb_domain::repo::plans;
use pgb_services::Ctx;
use pgb_telegram::format::pystr::{decimal_value, py_int_str};
use serde_json::Value;

use super::states::PANEL_LIMIT;
use super::texts::{ip_limit_text, plan_type_label, reset_strategy_label, to_persian_digits};
use crate::framework::{CallbackEvent, EditBuilder, EditTarget, SendBuilder};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::shared::keyboards::plan_buttons::{build_plan_admin_list_button, plan_has_display_override};

fn ascii_digits(text: &str) -> String {
    text.chars()
        .map(|ch| match decimal_value(u32::from(ch)) {
            Some(digit) if !ch.is_ascii_digit() => char::from_digit(digit, 10).unwrap_or(ch),
            _ => ch,
        })
        .collect()
}

pub fn py_float(text: &str) -> Option<f64> {
    pgb_services::pyval::py_float_str(&ascii_digits(text)).filter(|value| value.is_finite())
}

pub fn py_int_text(text: &str) -> Option<i64> {
    py_int_str(text)
}

pub fn is_number(msg: &str) -> bool {
    py_float(msg).is_some()
}

pub fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

pub fn truthy_text(value: &Value) -> Option<String> {
    value_text(value).filter(|text| !text.is_empty())
}

pub async fn state_text(ctx: &Ctx, user_id: i64, key: &str) -> Option<String> {
    truthy_text(&crate::state::get_data(ctx, user_id, key).await)
}

pub fn int_or_err(text: &str) -> anyhow::Result<i64> {
    py_int_text(text).ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {text:?}"))
}

pub fn float_or_err(text: &str) -> anyhow::Result<f64> {
    py_float(text).ok_or_else(|| anyhow::anyhow!("could not convert string to float: {text:?}"))
}

pub fn send_to(ctx: &Ctx, chat: i64, text: impl Into<String>) -> SendBuilder {
    SendBuilder::new(ctx.tg.clone(), chat, text)
}

pub fn edit_message(ctx: &Ctx, chat: i64, message_id: i32, text: impl Into<String>) -> EditBuilder {
    EditBuilder::new(
        ctx.tg.clone(),
        EditTarget {
            chat_id: chat,
            message_id,
        },
        Some(text.into()),
    )
}

pub enum InfoTarget<'a> {
    Callback(&'a CallbackEvent),
    Message(i32),
    Send,
}

pub struct PlanInfo<'a> {
    pub plan_id: &'a str,
    pub user_id: i64,
    pub panel_code: Option<String>,
    pub extra_message: Option<&'a str>,
    pub show_edit_buttons: bool,
    pub current_page: i64,
}

pub async fn display_plan_info(
    ctx: &Ctx,
    info: PlanInfo<'_>,
    target: InfoTarget<'_>,
) -> anyhow::Result<Option<i32>> {
    let Some(plan) = plans::get_plan(&ctx.app.db, info.plan_id).await else {
        match target {
            InfoTarget::Callback(event) => event.answer_alert(tr("admin_plans.not_found", &[])).await?,
            _ => {
                send_to(ctx, info.user_id, tr("admin_plans.not_found", &[])).await?;
            }
        }
        return Ok(None);
    };
    let panel_code = info.panel_code.unwrap_or_else(|| plan.panel_code.to_string());

    let reset_text = reset_strategy_label(&plan.data_limit_reset_strategy);
    let display_status = if plan_has_display_override(&plan) {
        tr("admin_plans.display_custom", &[])
    } else {
        tr("admin_plans.display_classic", &[])
    };
    let mut message = tr(
        "admin_plans.plan_info",
        &[
            ("volume", &float_repr(plan.storage)),
            ("price", &fmt_int_commas(py_int(plan.price))),
            ("duration", &plan.duration),
            ("plan_type", &plan_type_label(&plan.plan_type)),
            ("reset", &reset_text),
            ("ip_limit", &ip_limit_text(plan.ip_limit)),
            ("display", &display_status),
        ],
    );
    if let Some(extra) = info.extra_message.filter(|extra| !extra.is_empty()) {
        message.push_str(&format!("\n\n{extra}"));
    }

    let plan_id = info.plan_id;
    let page = info.current_page;
    let buttons: InlineRows = if info.show_edit_buttons {
        vec![
            vec![
                InlineButton::inline(
                    tr("admin_plans.edit_price_button", &[]),
                    format!("edit_price:{plan_id}"),
                ),
                InlineButton::inline(
                    tr("admin_plans.edit_volume_button", &[]),
                    format!("edit_storage:{plan_id}"),
                ),
            ],
            vec![
                InlineButton::inline(
                    tr("admin_plans.edit_duration_button", &[]),
                    format!("edit_duration:{plan_id}"),
                ),
                InlineButton::inline(
                    tr("admin_plans.edit_ip_limit_button", &[]),
                    format!("edit_ip_limit:{plan_id}"),
                ),
            ],
            vec![InlineButton::inline(
                tr("admin_plans.edit_display_button", &[]),
                format!("edit_plan_display:{plan_id}:{page}"),
            )],
            vec![InlineButton::inline(
                tr("admin_plans.delete_plan_button", &[]),
                format!("delete_plan:{plan_id}"),
            )],
            vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("BackToPlanList:{panel_code}:{page}"),
            )],
        ]
    } else {
        vec![vec![InlineButton::inline(
            tr("common.back", &[]),
            format!("plan_info:{plan_id}"),
        )]]
    };

    match target {
        InfoTarget::Callback(event) => {
            event.edit(message).buttons(buttons).await?;
            Ok(None)
        }
        InfoTarget::Message(message_id) => {
            edit_message(ctx, info.user_id, message_id, message)
                .buttons(buttons)
                .await?;
            Ok(None)
        }
        InfoTarget::Send => {
            let sent = send_to(ctx, info.user_id, message).buttons(buttons).await?;
            Ok(sent.id)
        }
    }
}

pub fn sort_by_storage(plans: &mut [pgb_domain::models::Plan]) {
    plans.sort_by(|a, b| a.storage.total_cmp(&b.storage));
}

pub async fn load_plans(ctx: &Ctx, panel_code: &str) -> Vec<pgb_domain::models::Plan> {
    match py_int_text(panel_code) {
        Some(code) => plans::get_all_plans(&ctx.app.db, Some(code), None).await,
        None if panel_code.is_empty() => plans::get_all_plans(&ctx.app.db, None, None).await,
        None => Vec::new(),
    }
}

pub async fn display_plans(
    ctx: &Ctx,
    user_id: i64,
    panel_code: &str,
    current_page: i64,
    callback: Option<&CallbackEvent>,
) -> anyhow::Result<()> {
    let mut plans = load_plans(ctx, panel_code).await;
    sort_by_storage(&mut plans);

    if plans.is_empty() {
        send_to(ctx, user_id, tr("admin_plans.no_plans", &[])).await?;
        return Ok(());
    }

    let total_plans = plans.len();
    let num_pages = total_plans.div_ceil(PANEL_LIMIT) as i64;
    let start_index = ((current_page - 1) * PANEL_LIMIT as i64).max(0) as usize;
    let end_index = (start_index + PANEL_LIMIT).min(total_plans);
    let current_plans = plans.get(start_index..end_index).unwrap_or_default();

    let persian: &dyn Fn(&str) -> String = &to_persian_digits;
    let mut rows: InlineRows = current_plans
        .iter()
        .map(|plan| {
            vec![build_plan_admin_list_button(
                plan,
                format!("plan_info:{}:{current_page}", plan.id),
                Some(persian),
            )]
        })
        .collect();
    let mut navigation = Vec::new();
    if current_page > 1 {
        navigation.push(InlineButton::inline(
            tr("my_services.prev_page", &[]),
            format!("PrevPlan:{panel_code}:{current_page}"),
        ));
    }
    if current_page < num_pages {
        navigation.push(InlineButton::inline(
            tr("my_services.next_page", &[]),
            format!("NextPlan:{panel_code}:{current_page}"),
        ));
    }
    rows.push(navigation);
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        "PlanManageSelectPanel",
    )]);

    let message_text = tr("admin_plans.plan_list", &[("count", &total_plans)]);
    match callback {
        Some(event) => event.edit(message_text).buttons(rows).await?,
        None => {
            send_to(ctx, user_id, message_text).buttons(rows).await?;
        }
    }
    Ok(())
}
