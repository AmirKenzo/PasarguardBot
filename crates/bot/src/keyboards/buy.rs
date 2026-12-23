use pgb_services::Ctx;

use super::common::{keyboard_button_config, styled_callback_button};
use super::markup::{InlineButton, InlineRows};
use super::registry::{button_default_or_key, button_default_style};

pub const DEFAULT_CANCEL_DATA: &str = "DataCancel";
async fn buy_inline_button(ctx: &Ctx, key: &str, data: impl Into<Vec<u8>>) -> InlineButton {
    let (default_style, default_icon) = button_default_style(key);
    let (text, style) = keyboard_button_config(
        &ctx.app.db,
        key,
        button_default_or_key(&ctx.app.i18n, key),
        default_style,
        default_icon,
    )
    .await;
    styled_callback_button(text, data, style)
}

pub async fn buy_cancel_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    buy_inline_button(ctx, "in.buy.cancel", data).await
}

pub async fn buy_back_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    buy_inline_button(ctx, "in.buy.back", data).await
}

pub async fn buy_confirm_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    buy_inline_button(ctx, "in.buy.confirm", data).await
}

pub async fn buy_topup_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    buy_inline_button(ctx, "in.buy.topup", data).await
}

pub async fn buy_discount_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    buy_inline_button(ctx, "in.buy.discount", data).await
}

pub async fn buy_default_username_button(ctx: &Ctx) -> InlineButton {
    buy_inline_button(ctx, "in.buy.default_username", "generate_username").await
}

pub async fn buy_retry_username_button(ctx: &Ctx) -> InlineButton {
    buy_inline_button(ctx, "in.buy.retry_username", "retry_buy_username").await
}

pub async fn buy_custom_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    buy_inline_button(ctx, "in.buy.custom", data).await
}

pub async fn buy_empty_list_button(ctx: &Ctx) -> InlineButton {
    buy_inline_button(ctx, "in.buy.empty_list", "backtopanels").await
}

pub async fn ms_flow_button(
    ctx: &Ctx,
    key: &str,
    data: impl Into<Vec<u8>>,
    default_text: Option<&str>,
) -> InlineButton {
    let default = default_text
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| button_default_or_key(&ctx.app.i18n, key));
    let (text, style) = keyboard_button_config(&ctx.app.db, key, default, None, None).await;
    styled_callback_button(text, data, style)
}

pub async fn ms_renew_discount_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    ms_flow_button(ctx, "in.ms.renew.discount", data, None).await
}

pub async fn ms_renew_back_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    ms_flow_button(ctx, "in.ms.renew.back", data, None).await
}

pub async fn ms_renew_confirm_button(ctx: &Ctx, data: impl Into<Vec<u8>>) -> InlineButton {
    ms_flow_button(ctx, "in.ms.renew.confirm", data, None).await
}

pub async fn ms_sub_links_prev_button(ctx: &Ctx, service_code: &str, current_page: i64) -> InlineButton {
    let data = format!("PrevSubLinks:{service_code}:{current_page}");
    ms_flow_button(ctx, "in.ms.sub_links.prev", data, None).await
}

pub async fn ms_sub_links_next_button(ctx: &Ctx, service_code: &str, current_page: i64) -> InlineButton {
    let data = format!("NextSubLinks:{service_code}:{current_page}");
    ms_flow_button(ctx, "in.ms.sub_links.next", data, None).await
}

pub async fn ms_sub_links_get_all_button(ctx: &Ctx, service_code: &str) -> InlineButton {
    let data = format!("get_single_links:{service_code}");
    ms_flow_button(ctx, "in.ms.sub_links.get_all", data, None).await
}

pub async fn ms_sub_links_back_button(ctx: &Ctx, data: &str) -> InlineButton {
    ms_flow_button(ctx, "in.ms.sub_links.back", data, None).await
}

pub async fn build_ms_renew_confirm_button_rows(
    ctx: &Ctx,
    confirm_data: &str,
    back_data: &str,
    discount_data: &str,
    topup: bool,
) -> InlineRows {
    let confirm = if topup {
        buy_topup_button(ctx, confirm_data).await
    } else {
        ms_renew_confirm_button(ctx, confirm_data).await
    };
    vec![
        vec![ms_renew_discount_button(ctx, discount_data).await],
        vec![ms_renew_back_button(ctx, back_data).await, confirm],
    ]
}

pub async fn build_buy_service_selection_rows(
    ctx: &Ctx,
    service_buttons: Vec<InlineButton>,
    columns: usize,
) -> InlineRows {
    let mut rows: InlineRows = service_buttons
        .chunks(columns.max(1))
        .map(<[InlineButton]>::to_vec)
        .collect();
    rows.push(vec![buy_cancel_button(ctx, DEFAULT_CANCEL_DATA).await]);
    rows
}

pub async fn build_buy_confirm_button_rows(
    ctx: &Ctx,
    confirm_data: &str,
    cancel_data: &str,
    discount_data: &str,
    with_discount: bool,
    topup: bool,
) -> InlineRows {
    let mut rows = Vec::new();
    if with_discount {
        rows.push(vec![buy_discount_button(ctx, discount_data).await]);
    }
    let confirm = if topup {
        buy_topup_button(ctx, confirm_data).await
    } else {
        buy_confirm_button(ctx, confirm_data).await
    };
    rows.push(vec![buy_cancel_button(ctx, cancel_data).await, confirm]);
    rows
}

pub async fn build_buy_username_prompt_rows(ctx: &Ctx) -> InlineRows {
    vec![
        vec![buy_default_username_button(ctx).await],
        vec![buy_cancel_button(ctx, DEFAULT_CANCEL_DATA).await],
    ]
}
