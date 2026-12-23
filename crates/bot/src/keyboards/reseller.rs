use pgb_services::Ctx;

use super::common::{keyboard_button_plain, styled_callback_button};
use super::markup::InlineButton;

// Shared with the shop buy / renew flows: one stored record per action.
const KEY_DISCOUNT: &str = "in.buy.discount";
const KEY_CANCEL: &str = "in.buy.cancel";
const KEY_BACK: &str = "in.buy.back";
const KEY_BUY_CONFIRM: &str = "in.buy.confirm";
const KEY_BUY_TOPUP: &str = "in.buy.topup";
const KEY_RENEW_CONFIRM: &str = "in.ms.renew.confirm";
const KEY_PAGE_PREV: &str = "in.ms.sub_links.prev";
const KEY_PAGE_NEXT: &str = "in.ms.sub_links.next";

async fn rs_inline_button(ctx: &Ctx, key: &str, data: impl Into<Vec<u8>>) -> InlineButton {
    let (text, style) = keyboard_button_plain(&ctx.app.db, key).await;
    styled_callback_button(text, data, style)
}

pub async fn rs_show_creds_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.show_creds",
        format!("ResellerAccount_creds:{account_code}"),
    )
    .await
}

pub async fn rs_change_password_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.change_password",
        format!("ResellerAccount_chpwd:{account_code}"),
    )
    .await
}

pub async fn rs_resume_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.resume",
        format!("ResellerAccount_resume:{account_code}"),
    )
    .await
}

pub async fn rs_pause_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.pause",
        format!("ResellerAccount_pause:{account_code}"),
    )
    .await
}

pub async fn rs_renew_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.renew",
        format!("ResellerAccount_renew:{account_code}"),
    )
    .await
}

pub async fn rs_usage_report_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.usage_report",
        format!("ResellerAccount_usage:{account_code}:0"),
    )
    .await
}

pub async fn rs_usage_cap_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.usage_cap",
        format!("ResellerAccount_usage_cap:{account_code}"),
    )
    .await
}

pub async fn rs_usage_cap_set_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    let data = format!("ResellerAccount_usage_cap_set:{account_code}");
    rs_inline_button(ctx, "in.rs.usage_cap_set", data).await
}

pub async fn rs_usage_cap_clear_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    let data = format!("ResellerAccount_usage_cap_clear:{account_code}");
    rs_inline_button(ctx, "in.rs.usage_cap_clear", data).await
}

pub async fn rs_buy_capacity_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    let data = format!("ResellerAccount_capacity:{account_code}");
    rs_inline_button(ctx, "in.rs.buy_user_capacity", data).await
}

pub async fn rs_extra_days_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.extra_days",
        format!("ResellerAccount_addon:{account_code}:d"),
    )
    .await
}

pub async fn rs_extra_volume_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.extra_volume",
        format!("ResellerAccount_addon:{account_code}:v"),
    )
    .await
}

pub async fn rs_addon_confirm_button(ctx: &Ctx, account_code: i64, token: &str, topup: bool) -> InlineButton {
    let key = if topup { KEY_BUY_TOPUP } else { KEY_BUY_CONFIRM };
    let data = format!("ResellerAccount_addon_confirm:{account_code}:{token}");
    rs_inline_button(ctx, key, data).await
}

pub async fn rs_addon_back_button(ctx: &Ctx, account_code: i64, token: &str) -> InlineButton {
    rs_inline_button(
        ctx,
        KEY_BACK,
        format!("ResellerAccount_addon:{account_code}:{token}"),
    )
    .await
}

pub async fn rs_addon_cancel_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(ctx, KEY_CANCEL, format!("ResellerAccount_view:{account_code}")).await
}

pub async fn rs_delete_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(
        ctx,
        "in.rs.delete",
        format!("ResellerAccount_delete:{account_code}"),
    )
    .await
}

pub async fn rs_back_list_button(ctx: &Ctx) -> InlineButton {
    rs_inline_button(ctx, KEY_BACK, "ResellerMy_list").await
}

pub async fn rs_buy_cancel_button(ctx: &Ctx) -> InlineButton {
    rs_inline_button(ctx, KEY_CANCEL, "ResellerBuy_cancel").await
}

pub async fn rs_buy_confirm_button(ctx: &Ctx, topup: bool) -> InlineButton {
    let key = if topup { KEY_BUY_TOPUP } else { KEY_BUY_CONFIRM };
    rs_inline_button(ctx, key, "ResellerBuy_confirm").await
}

pub async fn rs_buy_discount_button(ctx: &Ctx) -> InlineButton {
    rs_inline_button(ctx, KEY_DISCOUNT, "ResellerBuy_apply_discount").await
}

pub async fn rs_buy_back_button(ctx: &Ctx, data: &str) -> InlineButton {
    rs_inline_button(ctx, KEY_BACK, data).await
}

pub async fn rs_buy_random_username_button(ctx: &Ctx) -> InlineButton {
    rs_inline_button(ctx, "in.rs.buy_random_username", "ResellerBuy_random_username").await
}

pub async fn rs_account_back_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(ctx, KEY_BACK, format!("ResellerAccount_view:{account_code}")).await
}

pub async fn rs_renew_discount_button(ctx: &Ctx, account_code: i64, plan_id: i64) -> InlineButton {
    let data = format!("ResellerAccount_renew_discount:{account_code}:{plan_id}");
    rs_inline_button(ctx, KEY_DISCOUNT, data).await
}

pub async fn rs_renew_confirm_button(ctx: &Ctx, account_code: i64, plan_id: i64) -> InlineButton {
    let data = format!("ResellerAccount_renew_confirm:{account_code}:{plan_id}");
    rs_inline_button(ctx, KEY_RENEW_CONFIRM, data).await
}

pub async fn rs_renew_back_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(ctx, KEY_BACK, format!("ResellerAccount_view:{account_code}")).await
}

pub async fn rs_delete_confirm_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    let data = format!("ResellerAccount_delete_confirm:{account_code}");
    rs_inline_button(ctx, "in.rs.delete_confirm", data).await
}

pub async fn rs_delete_final_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    let data = format!("ResellerAccount_delete_final:{account_code}");
    rs_inline_button(ctx, "in.rs.delete_final", data).await
}

pub async fn rs_delete_cancel_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(ctx, KEY_CANCEL, format!("ResellerAccount_view:{account_code}")).await
}

pub async fn rs_chpwd_confirm_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    let data = format!("ResellerAccount_chpwd_confirm:{account_code}");
    rs_inline_button(ctx, "in.rs.chpwd_confirm", data).await
}

pub async fn rs_chpwd_cancel_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(ctx, KEY_CANCEL, format!("ResellerAccount_view:{account_code}")).await
}

pub async fn rs_usage_prev_button(ctx: &Ctx, account_code: i64, page: i64) -> InlineButton {
    let data = format!("ResellerAccount_usage:{account_code}:{}", page - 1);
    rs_inline_button(ctx, KEY_PAGE_PREV, data).await
}

pub async fn rs_usage_next_button(ctx: &Ctx, account_code: i64, page: i64) -> InlineButton {
    let data = format!("ResellerAccount_usage:{account_code}:{}", page + 1);
    rs_inline_button(ctx, KEY_PAGE_NEXT, data).await
}

pub async fn rs_usage_back_button(ctx: &Ctx, account_code: i64) -> InlineButton {
    rs_inline_button(ctx, KEY_BACK, format!("ResellerAccount_view:{account_code}")).await
}

pub async fn brs_entry_button(ctx: &Ctx, data: &str) -> InlineButton {
    rs_inline_button(ctx, "in.brs.entry", data).await
}

pub async fn brs_my_entry_button(ctx: &Ctx, data: &str, suffix: &str) -> InlineButton {
    let key = "in.brs.my_entry";
    let (text, style) = keyboard_button_plain(&ctx.app.db, key).await;
    styled_callback_button(format!("{text}{suffix}"), data, style)
}

pub async fn brs_request_button(ctx: &Ctx, data: &str) -> InlineButton {
    rs_inline_button(ctx, "in.brs.request", data).await
}

pub async fn brs_back_button(ctx: &Ctx, data: &str) -> InlineButton {
    rs_inline_button(ctx, "in.brs.back", data).await
}

pub async fn brs_back_list_button(ctx: &Ctx) -> InlineButton {
    rs_inline_button(ctx, "in.brs.back_list", "ResellerMy_list").await
}

pub async fn rs_buy_start_button(ctx: &Ctx) -> InlineButton {
    rs_inline_button(ctx, "in.rs.buy_start", "ResellerBuy_start").await
}

pub fn brs_plain_button(label: &str, data: &str) -> InlineButton {
    styled_callback_button(label, data, None)
}
