use pgb_core::i18n::tr;
use std::collections::BTreeSet;

use pgb_domain::models::{ResellerAccount, ResellerPlan};
use pgb_services::Ctx;
use pgb_services::reseller::manage::{
    ACTION_BUY_CAPACITY, ACTION_CHANGE_PASSWORD, ACTION_CREDENTIALS, ACTION_DELETE, ACTION_EXTRA_DAYS,
    ACTION_EXTRA_VOLUME, ACTION_PAUSE, ACTION_RENEW, ACTION_RESUME, ACTION_USAGE_CAP, ACTION_USAGE_REPORT,
};

use crate::keyboards::InlineButton;
use crate::keyboards::common::build_telegram_button_style;
use crate::keyboards::reseller as rs;
use crate::plugins::user::reseller::helpers::{Rows, format_plan_button_text, to_button};
use crate::shared::reseller_plan_guides::{addon_presets, addon_token_of, addon_unit};

const ACCOUNT_MENU_ORDER: [&str; 11] = [
    ACTION_CREDENTIALS,
    ACTION_CHANGE_PASSWORD,
    ACTION_RESUME,
    ACTION_PAUSE,
    ACTION_RENEW,
    ACTION_EXTRA_DAYS,
    ACTION_EXTRA_VOLUME,
    ACTION_BUY_CAPACITY,
    ACTION_USAGE_REPORT,
    ACTION_USAGE_CAP,
    ACTION_DELETE,
];

pub fn ordered_actions(actions: &BTreeSet<&'static str>) -> Vec<&'static str> {
    let mut ordered: Vec<&'static str> = ACCOUNT_MENU_ORDER
        .iter()
        .copied()
        .filter(|action| actions.contains(action))
        .collect();
    if ordered.contains(&ACTION_RESUME) && ordered.contains(&ACTION_PAUSE) {
        ordered.retain(|action| *action != ACTION_PAUSE);
    }
    ordered
}

pub async fn account_action_button(ctx: &Ctx, action: &str, account_code: i64) -> Option<InlineButton> {
    let button = match action {
        ACTION_CREDENTIALS => rs::rs_show_creds_button(ctx, account_code).await,
        ACTION_CHANGE_PASSWORD => rs::rs_change_password_button(ctx, account_code).await,
        ACTION_RESUME => rs::rs_resume_button(ctx, account_code).await,
        ACTION_PAUSE => rs::rs_pause_button(ctx, account_code).await,
        ACTION_RENEW => rs::rs_renew_button(ctx, account_code).await,
        ACTION_EXTRA_DAYS => rs::rs_extra_days_button(ctx, account_code).await,
        ACTION_EXTRA_VOLUME => rs::rs_extra_volume_button(ctx, account_code).await,
        ACTION_BUY_CAPACITY => rs::rs_buy_capacity_button(ctx, account_code).await,
        ACTION_USAGE_REPORT => rs::rs_usage_report_button(ctx, account_code).await,
        ACTION_USAGE_CAP => rs::rs_usage_cap_button(ctx, account_code).await,
        ACTION_DELETE => rs::rs_delete_button(ctx, account_code).await,
        _ => return None,
    };
    Some(button)
}

pub async fn build_reseller_plan_buttons(ctx: &Ctx, plans: &[ResellerPlan]) -> Rows {
    let mut rows: Rows = Vec::new();
    for plan in plans {
        let text = format_plan_button_text(plan);
        let style = build_telegram_button_style(plan.button_style.as_deref(), plan.button_icon);
        let button = crate::keyboards::common::styled_callback_button(
            text,
            format!("ResellerPlan_{}", plan.id),
            style,
        );
        rows.push(vec![to_button(button)]);
    }
    rows.push(vec![to_button(rs::rs_buy_cancel_button(ctx).await)]);
    rows
}

pub async fn build_reseller_confirm_buttons(ctx: &Ctx, show_discount: bool, topup: bool) -> Rows {
    let mut rows: Rows = Vec::new();
    if show_discount {
        rows.push(vec![to_button(rs::rs_buy_discount_button(ctx).await)]);
    }
    rows.push(vec![to_button(rs::rs_buy_confirm_button(ctx, topup).await)]);
    rows.push(vec![to_button(InlineButton::inline(
        tr("reseller.how_it_works_button", &[]),
        "ResellerBuy_guide",
    ))]);
    rows.push(vec![to_button(
        rs::rs_buy_back_button(ctx, "ResellerBuy_back_username").await,
    )]);
    rows.push(vec![to_button(rs::rs_buy_cancel_button(ctx).await)]);
    rows
}

pub async fn build_reseller_renew_confirm_buttons(
    ctx: &Ctx,
    account_code: i64,
    plan_id: i64,
    show_discount: bool,
) -> Rows {
    let mut rows: Rows = Vec::new();
    if show_discount {
        rows.push(vec![to_button(
            rs::rs_renew_discount_button(ctx, account_code, plan_id).await,
        )]);
    }
    rows.push(vec![to_button(
        rs::rs_renew_confirm_button(ctx, account_code, plan_id).await,
    )]);
    rows.push(vec![to_button(rs::rs_renew_back_button(ctx, account_code).await)]);
    rows
}

pub async fn build_my_resellers_list_buttons(accounts: &[ResellerAccount]) -> Rows {
    accounts
        .iter()
        .map(|account| {
            vec![to_button(InlineButton::inline(
                format!("🏢 {} · #{}", account.username, account.code),
                format!("ResellerAccount_view:{}", account.code),
            ))]
        })
        .collect()
}

pub async fn build_addon_preset_buttons(ctx: &Ctx, account_code: i64, addon: &str) -> Rows {
    let token = addon_token_of(addon).unwrap_or_default();
    let unit = addon_unit(addon).unwrap_or_default();
    let presets = addon_presets(addon).unwrap_or([0; 6]);
    let mut rows: Rows = presets
        .chunks(3)
        .map(|chunk| {
            chunk
                .iter()
                .map(|n| {
                    to_button(InlineButton::inline(
                        format!("{n} {unit}"),
                        format!("ResellerAccount_addon_amount:{account_code}:{token}:{n}"),
                    ))
                })
                .collect()
        })
        .collect();
    rows.push(vec![to_button(InlineButton::inline(
        tr("reseller.custom_quantity_button", &[]),
        format!("ResellerAccount_addon_custom:{account_code}:{token}"),
    ))]);
    rows.push(vec![to_button(
        rs::rs_account_back_button(ctx, account_code).await,
    )]);
    rows
}

pub async fn build_addon_confirm_buttons(ctx: &Ctx, account_code: i64, addon: &str, topup: bool) -> Rows {
    let token = addon_token_of(addon).unwrap_or_default();
    vec![
        vec![to_button(
            rs::rs_addon_confirm_button(ctx, account_code, token, topup).await,
        )],
        vec![to_button(
            rs::rs_addon_back_button(ctx, account_code, token).await,
        )],
        vec![to_button(rs::rs_addon_cancel_button(ctx, account_code).await)],
    ]
}

pub async fn build_usage_cap_menu_buttons(ctx: &Ctx, account_code: i64, has_cap: bool) -> Rows {
    let mut rows: Rows = vec![vec![to_button(
        rs::rs_usage_cap_set_button(ctx, account_code).await,
    )]];
    if has_cap {
        rows.push(vec![to_button(
            rs::rs_usage_cap_clear_button(ctx, account_code).await,
        )]);
    }
    rows.push(vec![to_button(rs::rs_usage_back_button(ctx, account_code).await)]);
    rows
}

pub async fn build_password_confirm_buttons(ctx: &Ctx, account_code: i64) -> Rows {
    vec![
        vec![to_button(rs::rs_chpwd_confirm_button(ctx, account_code).await)],
        vec![to_button(rs::rs_chpwd_cancel_button(ctx, account_code).await)],
    ]
}

pub async fn build_delete_confirm_buttons(ctx: &Ctx, account_code: i64) -> Rows {
    vec![
        vec![to_button(rs::rs_delete_confirm_button(ctx, account_code).await)],
        vec![to_button(rs::rs_delete_cancel_button(ctx, account_code).await)],
    ]
}

pub async fn build_delete_final_buttons(ctx: &Ctx, account_code: i64) -> Rows {
    vec![
        vec![to_button(rs::rs_delete_final_button(ctx, account_code).await)],
        vec![to_button(rs::rs_delete_cancel_button(ctx, account_code).await)],
    ]
}

pub async fn build_usage_history_buttons(
    ctx: &Ctx,
    account_code: i64,
    page: i64,
    has_prev: bool,
    has_next: bool,
) -> Rows {
    let mut rows: Rows = Vec::new();
    let mut nav = Vec::new();
    if has_prev {
        nav.push(to_button(rs::rs_usage_prev_button(ctx, account_code, page).await));
    }
    if has_next {
        nav.push(to_button(rs::rs_usage_next_button(ctx, account_code, page).await));
    }
    if !nav.is_empty() {
        rows.push(nav);
    }
    rows.push(vec![to_button(rs::rs_usage_back_button(ctx, account_code).await)]);
    rows
}
