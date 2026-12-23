use crate::plugins::user::reseller::callbacks::usage_cap_menu_text;
use pgb_core::i18n::tr;
use pgb_domain::format::dates::{DateInput, time_date, timestamp_to_persian_expiry};
use pgb_domain::models::ResellerAccount;
use pgb_domain::repo::{reseller_accounts, reseller_plans, user as user_repo};
use pgb_services::Ctx;
use pgb_services::billing::user_state::{delete_data, get_step, set_data, set_step};
use pgb_services::panels::admins::{get_reseller_admin, get_reseller_admin_user_count};
use pgb_services::panels::load_panel;
use pgb_services::reseller::admin_tools::{
    change_plan_by_admin, delete_account_by_admin, forgive_unbilled_usage, pause_account_by_admin,
    renew_reseller_account_by_admin, reset_password_by_admin, resume_account_by_admin, resync_with_panel,
    set_reseller_usage_cap_by_admin,
};
use pgb_services::reseller::plan_rules::{Need, USAGE, is_renewable, rule_for};
use pgb_services::reseller::pricing::calculate_purchase_price;
use pgb_telegram::ParseMode;

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::admin::{
    build_admin_reseller_account_buttons, build_admin_reseller_chpwd_confirm_buttons,
    build_admin_reseller_delete_confirm_buttons, build_admin_reseller_delete_final_buttons,
    build_admin_reseller_list_buttons, build_admin_reseller_usage_cap_buttons,
};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::user::reseller::helpers::{
    RenewPreview, build_reseller_account_detail_text, build_reseller_renew_confirm_text,
    format_plan_button_text,
};
use crate::shared::reseller_plan_guides::{admin_mode_name, format_field_value, max_users_label};

use super::super::states::{
    RESELLER_TOOL_CODE_KEY, RESELLER_TOOL_KIND_KEY, RESELLER_TOOL_USER_KEY, STEP_ADMIN_RESELLER_TOOL,
    STEP_ADMIN_RESELLER_USAGE_CAP_INPUT, STEP_MTO_USER_INFO, USAGE_CAP_CODE_KEY, USAGE_CAP_USER_KEY,
};

async fn alert(event: &CallbackEvent, text: impl Into<String>) -> HandlerResult {
    event.answer_alert(text).await?;
    Ok(())
}

async fn get_user_reseller(ctx: &Ctx, user_id: i64, code: Option<i64>) -> Option<ResellerAccount> {
    let code = code?;
    reseller_accounts::get_account(&ctx.app.db, code)
        .await
        .ok()
        .filter(|account| account.telegram_id == user_id)
}

async fn edit_markdown(event: &CallbackEvent, text: impl Into<String>, rows: InlineRows) -> HandlerResult {
    event
        .edit(text)
        .buttons(rows)
        .parse_mode(ParseMode::Markdown)
        .await?;
    Ok(())
}

async fn show_detail(event: &CallbackEvent, user_id: i64, account: &ResellerAccount) -> HandlerResult {
    let text = build_reseller_account_detail_text(event.ctx(), account, false).await;
    edit_markdown(
        event,
        text,
        build_admin_reseller_account_buttons(user_id, account),
    )
    .await
}

async fn show_fresh_detail(event: &CallbackEvent, user_id: i64, code: i64) -> HandlerResult {
    if let Ok(account) = reseller_accounts::get_account(&event.ctx().app.db, code).await {
        show_detail(event, user_id, &account).await?;
    }
    Ok(())
}

fn back_to_account(user_id: i64, code: i64) -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("AdminReseller_view:{user_id}:{code}"),
    )]]
}

async fn tool_result(event: &CallbackEvent, user_id: i64, code: i64, ok: bool, msg: &str) -> HandlerResult {
    let prefix = if ok { "✅ " } else { "❌ " };
    alert(event, format!("{prefix}{msg}")).await?;
    show_fresh_detail(event, user_id, code).await
}

fn opt_f64(value: Option<i64>) -> Option<f64> {
    value.map(|v| v as f64)
}

fn tool_prompt(kind: &str, username: &str, current: &str) -> String {
    match kind {
        "volume_set" => tr(
            "manage_user.volume_set_prompt",
            &[("username", &username), ("current", &current)],
        ),
        "volume_add" => tr(
            "manage_user.volume_add_prompt",
            &[("username", &username), ("current", &current)],
        ),
        "days" => tr(
            "manage_user.days_add_prompt",
            &[("username", &username), ("current", &current)],
        ),
        _ => tr(
            "manage_user.max_users_prompt",
            &[("username", &username), ("current", &current)],
        ),
    }
}

async fn prompt_tool(
    event: &CallbackEvent,
    user_id: i64,
    account: &ResellerAccount,
    kind: &str,
) -> HandlerResult {
    let ctx = event.ctx();
    let sender = event.sender_id();
    let current = match kind {
        "volume_set" | "volume_add" => format_field_value("data_limit", opt_f64(account.data_limit)),
        "days" => match account.expiration_time.filter(|ts| *ts != 0) {
            Some(ts) => timestamp_to_persian_expiry(DateInput::Timestamp(ts as f64))?,
            None => tr("reseller_guide.no_expiry", &[]),
        },
        _ => max_users_label(account.max_users, account.extra_users),
    };
    set_data(ctx, sender, RESELLER_TOOL_USER_KEY, user_id.to_string()).await;
    set_data(ctx, sender, RESELLER_TOOL_CODE_KEY, account.code.to_string()).await;
    set_data(ctx, sender, RESELLER_TOOL_KIND_KEY, kind).await;
    set_step(ctx, sender, STEP_ADMIN_RESELLER_TOOL).await;
    edit_markdown(
        event,
        tool_prompt(kind, &account.username, &current),
        back_to_account(user_id, account.code),
    )
    .await
}

async fn admin_used_traffic(ctx: &Ctx, account: &ResellerAccount) -> Option<(i64, i64)> {
    let mut panel = load_panel(ctx, account.panel_code).await.ok().flatten()?;
    let admin = get_reseller_admin(ctx, &mut panel, account.panel_admin_id)
        .await
        .ok()
        .flatten()?;
    Some((admin.data_limit.unwrap_or(0), admin.used_traffic.unwrap_or(0)))
}

pub async fn handle_admin_reseller_callbacks(event: &CallbackEvent, data: &str) -> anyhow::Result<bool> {
    if !data.starts_with("AdminReseller_") {
        return Ok(false);
    }
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let sender = event.sender_id();
    let parts: Vec<&str> = data.split(':').collect();
    let action = parts[0].replace("AdminReseller_", "");
    let user_id = pgb_domain::repo::services::py_int_str(parts.get(1).copied().unwrap_or_default())
        .ok_or_else(|| anyhow::anyhow!("invalid reseller callback data: {data}"))?;
    let account_code = match parts.get(2) {
        Some(raw) => Some(super::super::service::py_int(raw)?),
        None => None,
    };
    let plan_id = match parts.get(3) {
        Some(raw) => Some(super::super::service::py_int(raw)?),
        None => None,
    };
    let code = account_code.unwrap_or_default();
    let account = get_user_reseller(ctx, user_id, account_code).await;

    if action == "chplan_pick" {
        let plan = match plan_id.filter(|id| *id != 0) {
            Some(id) => reseller_plans::get_plan(db, id).await,
            None => None,
        };
        let (Some(account), Some(plan)) = (account, plan) else {
            alert(event, tr("manage_user.reseller_or_plan_not_found", &[])).await?;
            return Ok(true);
        };
        let current_plan = account
            .plan_id
            .filter(|id| *id != 0)
            .map_or_else(|| "—".to_string(), |id| id.to_string());
        edit_markdown(
            event,
            tr(
                "manage_user.change_plan_confirm",
                &[
                    ("username", &account.username),
                    ("current_plan", &current_plan),
                    ("plan_id", &plan.id),
                    ("plan", &format_plan_button_text(&plan)),
                ],
            ),
            vec![
                vec![InlineButton::inline(
                    tr("manage_user.change_plan_confirm_button", &[]),
                    format!("AdminReseller_chplan_do:{user_id}:{code}:{}", plan.id),
                )],
                vec![InlineButton::inline(
                    tr("common.back", &[]),
                    format!("AdminReseller_chplan:{user_id}:{code}"),
                )],
            ],
        )
        .await?;
        return Ok(true);
    }
    if action == "chplan_do" {
        let (Some(account), Some(plan_id)) = (account, plan_id.filter(|id| *id != 0)) else {
            alert(event, tr("manage_user.reseller_or_plan_not_found", &[])).await?;
            return Ok(true);
        };
        let (ok, msg) = change_plan_by_admin(ctx, &account, plan_id, sender).await?;
        tool_result(event, user_id, code, ok, &msg).await?;
        return Ok(true);
    }

    let known = [
        "view",
        "creds",
        "pause",
        "resume",
        "delete",
        "delete_confirm",
        "delete_final",
        "chpwd",
        "chpwd_confirm",
        "renew_plan",
        "renew",
        "days",
        "maxusers",
        "volume_set",
        "volume_add",
        "volume",
        "chplan",
        "resync",
        "forgive",
        "forgive_do",
        "usage_cap",
        "usage_cap_set",
        "usage_cap_clear",
    ];
    if !known.contains(&action.as_str()) {
        return Ok(false);
    }
    let Some(account) = account else {
        alert(event, tr("reseller.account_not_found", &[])).await?;
        return Ok(true);
    };

    match action.as_str() {
        "view" => {
            let step = get_step(ctx, sender).await;
            if matches!(
                step.as_deref(),
                Some(STEP_ADMIN_RESELLER_TOOL | STEP_ADMIN_RESELLER_USAGE_CAP_INPUT)
            ) {
                for key in [
                    RESELLER_TOOL_USER_KEY,
                    RESELLER_TOOL_CODE_KEY,
                    RESELLER_TOOL_KIND_KEY,
                ] {
                    delete_data(ctx, sender, key).await;
                }
                set_step(ctx, sender, STEP_MTO_USER_INFO).await;
            }
            show_detail(event, user_id, &account).await?;
        }
        "creds" => {
            let text = build_reseller_account_detail_text(ctx, &account, true).await;
            edit_markdown(
                event,
                text,
                build_admin_reseller_account_buttons(user_id, &account),
            )
            .await?;
        }
        "pause" | "resume" => {
            let (ok, msg) = if action == "pause" {
                pause_account_by_admin(ctx, &account, sender).await?
            } else {
                resume_account_by_admin(ctx, &account, sender).await?
            };
            alert(event, msg).await?;
            if ok {
                show_fresh_detail(event, user_id, code).await?;
            }
        }
        "delete" => {
            let mut sub_users = 0;
            if let Some(mut panel) = load_panel(ctx, account.panel_code).await? {
                sub_users = get_reseller_admin_user_count(ctx, &mut panel, account.panel_admin_id)
                    .await
                    .unwrap_or(0);
            }
            edit_markdown(
                event,
                tr(
                    "manage_user.delete_reseller_warning",
                    &[("username", &account.username), ("count", &sub_users)],
                ),
                build_admin_reseller_delete_confirm_buttons(user_id, code),
            )
            .await?;
        }
        "delete_confirm" => {
            edit_markdown(
                event,
                tr("reseller.delete_final", &[("username", &account.username)]),
                build_admin_reseller_delete_final_buttons(user_id, code),
            )
            .await?;
        }
        "delete_final" => {
            let (ok, msg) = delete_account_by_admin(ctx, &account, sender).await?;
            alert(event, msg).await?;
            if ok {
                let accounts = reseller_accounts::get_accounts_by_user(db, user_id).await;
                if accounts.is_empty() {
                    edit_markdown(
                        event,
                        tr("manage_user.resellers_none", &[("user_id", &user_id)]),
                        vec![vec![InlineButton::inline(
                            tr("common.back", &[]),
                            format!("BackToUserManagement:{user_id}"),
                        )]],
                    )
                    .await?;
                } else {
                    edit_markdown(
                        event,
                        tr(
                            "manage_user.resellers_title",
                            &[("user_id", &user_id), ("count", &accounts.len())],
                        ),
                        build_admin_reseller_list_buttons(user_id, &accounts),
                    )
                    .await?;
                }
            }
        }
        "chpwd" => {
            edit_markdown(
                event,
                tr(
                    "manage_user.change_password_confirm",
                    &[("username", &account.username)],
                ),
                build_admin_reseller_chpwd_confirm_buttons(user_id, code),
            )
            .await?;
        }
        "chpwd_confirm" => {
            let (ok, msg, _) = reset_password_by_admin(ctx, &account, sender).await?;
            if !ok {
                alert(event, msg).await?;
                return Ok(true);
            }
            if let Ok(account) = reseller_accounts::get_account(db, code).await {
                let text = build_reseller_account_detail_text(ctx, &account, true).await;
                edit_markdown(
                    event,
                    text,
                    build_admin_reseller_account_buttons(user_id, &account),
                )
                .await?;
            }
            event.answer_text(tr("manage_user.password_changed", &[])).await?;
        }
        "renew_plan" => {
            if !is_renewable(&account.pricing_mode) || plan_id.unwrap_or(0) != account.plan_id.unwrap_or(0) {
                alert(event, tr("manage_user.renew_same_plan_only", &[])).await?;
                return Ok(true);
            }
            let (success, msg) =
                renew_reseller_account_by_admin(ctx, code, plan_id.unwrap_or(0), user_id, sender).await?;
            alert(event, msg).await?;
            if success {
                show_fresh_detail(event, user_id, code).await?;
            }
        }
        "renew" => {
            if !is_renewable(&account.pricing_mode) {
                alert(event, tr("manage_user.renew_fixed_only", &[])).await?;
                return Ok(true);
            }
            let plan = match account.plan_id.filter(|id| *id != 0) {
                Some(id) => reseller_plans::get_plan(db, id).await,
                None => None,
            };
            let Some(plan) = plan else {
                alert(event, tr("manage_user.renew_plan_missing", &[])).await?;
                return Ok(true);
            };
            let (current_limit, used_traffic) = admin_used_traffic(ctx, &account)
                .await
                .unwrap_or((account.data_limit.unwrap_or(0), 0));
            let target_user = user_repo::read_user(db, user_id).await.ok().flatten();
            let text = build_reseller_renew_confirm_text(
                &account,
                &plan,
                &RenewPreview {
                    current_limit,
                    used_traffic,
                    now: time_date(None)?.stamp,
                    balance: target_user.map(|user| user.amount.unwrap_or(0)),
                    discount_code: None,
                    amount: calculate_purchase_price(&plan, None),
                },
            );
            let mut rows = vec![vec![InlineButton::inline(
                tr("manage_user.renew_confirm_button", &[]),
                format!("AdminReseller_renew_plan:{user_id}:{code}:{}", plan.id),
            )]];
            rows.extend(back_to_account(user_id, code));
            edit_markdown(event, tr("manage_user.renew_confirm", &[("text", &text)]), rows).await?;
        }
        "days" | "maxusers" | "volume_set" | "volume_add" => {
            if action == "days" && account.expiration_time.unwrap_or(0) == 0 {
                alert(event, tr("manage_user.reseller_no_expiry", &[])).await?;
                return Ok(true);
            }
            if action.starts_with("volume") && rule_for(Some(&account.pricing_mode)).volume == Need::None {
                alert(event, tr("manage_user.volume_always_unlimited", &[])).await?;
                return Ok(true);
            }
            if action == "volume_add" && account.data_limit.unwrap_or(0) <= 0 {
                alert(event, tr("manage_user.volume_unlimited_now", &[])).await?;
                return Ok(true);
            }
            prompt_tool(event, user_id, &account, &action).await?;
        }
        "volume" => {
            if rule_for(Some(&account.pricing_mode)).volume == Need::None {
                alert(event, tr("manage_user.volume_always_unlimited", &[])).await?;
                return Ok(true);
            }
            let mut rows = vec![vec![InlineButton::inline(
                tr("manage_user.volume_set_button", &[]),
                format!("AdminReseller_volume_set:{user_id}:{code}"),
            )]];
            if account.data_limit.unwrap_or(0) > 0 {
                rows.push(vec![InlineButton::inline(
                    tr("manage_user.volume_add_button", &[]),
                    format!("AdminReseller_volume_add:{user_id}:{code}"),
                )]);
            }
            rows.extend(back_to_account(user_id, code));
            edit_markdown(
                event,
                tr(
                    "manage_user.volume_menu",
                    &[
                        ("username", &account.username),
                        (
                            "volume",
                            &format_field_value("data_limit", opt_f64(account.data_limit)),
                        ),
                    ],
                ),
                rows,
            )
            .await?;
        }
        "chplan" => {
            let plans: Vec<_> = reseller_plans::get_all_plans(db, Some(account.panel_code), false)
                .await
                .into_iter()
                .filter(|plan| plan.pricing_mode == account.pricing_mode && Some(plan.id) != account.plan_id)
                .collect();
            if plans.is_empty() {
                alert(
                    event,
                    tr(
                        "manage_user.no_other_plan",
                        &[("mode", &admin_mode_name(Some(&account.pricing_mode)))],
                    ),
                )
                .await?;
                return Ok(true);
            }
            let mut rows: InlineRows = plans
                .iter()
                .map(|plan| {
                    vec![InlineButton::inline(
                        if plan.enable {
                            format_plan_button_text(plan)
                        } else {
                            format!(
                                "{}{}",
                                format_plan_button_text(plan),
                                tr("manage_user.plan_disabled_suffix", &[])
                            )
                        },
                        format!("AdminReseller_chplan_pick:{user_id}:{code}:{}", plan.id),
                    )]
                })
                .collect();
            rows.extend(back_to_account(user_id, code));
            let current_plan = account
                .plan_id
                .filter(|id| *id != 0)
                .map_or_else(|| "—".to_string(), |id| id.to_string());
            edit_markdown(
                event,
                tr(
                    "manage_user.change_plan_menu",
                    &[
                        ("username", &account.username),
                        ("current_plan", &current_plan),
                        ("mode", &admin_mode_name(Some(&account.pricing_mode))),
                    ],
                ),
                rows,
            )
            .await?;
        }
        "resync" => {
            let (ok, msg) = resync_with_panel(ctx, &account, sender).await?;
            tool_result(event, user_id, code, ok, &msg).await?;
        }
        "forgive" => {
            if account.pricing_mode != USAGE {
                alert(event, tr("manage_user.usage_plan_only", &[])).await?;
                return Ok(true);
            }
            let mut rows = vec![vec![InlineButton::inline(
                tr("manage_user.forgive_confirm_button", &[]),
                format!("AdminReseller_forgive_do:{user_id}:{code}"),
            )]];
            rows.extend(back_to_account(user_id, code));
            edit_markdown(
                event,
                tr("manage_user.forgive_confirm", &[("username", &account.username)]),
                rows,
            )
            .await?;
        }
        "forgive_do" => {
            let (ok, msg) = forgive_unbilled_usage(ctx, &account, sender).await?;
            tool_result(event, user_id, code, ok, &msg).await?;
        }
        "usage_cap" => {
            if account.pricing_mode != "usage" {
                alert(event, tr("reseller.cap_usage_only", &[])).await?;
                return Ok(true);
            }
            delete_data(ctx, sender, USAGE_CAP_USER_KEY).await;
            delete_data(ctx, sender, USAGE_CAP_CODE_KEY).await;
            set_step(ctx, sender, STEP_MTO_USER_INFO).await;
            let used = admin_used_traffic(ctx, &account)
                .await
                .map_or(0, |(_, used)| used);
            edit_markdown(
                event,
                usage_cap_menu_text(&account, used),
                build_admin_reseller_usage_cap_buttons(
                    user_id,
                    code,
                    account.usage_cap_bytes.unwrap_or(0) != 0,
                ),
            )
            .await?;
        }
        "usage_cap_set" => {
            if account.pricing_mode != "usage" {
                alert(event, tr("reseller.cap_usage_only", &[])).await?;
                return Ok(true);
            }
            set_data(ctx, sender, USAGE_CAP_USER_KEY, user_id.to_string()).await;
            set_data(ctx, sender, USAGE_CAP_CODE_KEY, code.to_string()).await;
            set_step(ctx, sender, STEP_ADMIN_RESELLER_USAGE_CAP_INPUT).await;
            edit_markdown(
                event,
                tr("reseller.ask_cap", &[("username", &account.username)]),
                vec![vec![InlineButton::inline(
                    tr("common.back", &[]),
                    format!("AdminReseller_usage_cap:{user_id}:{code}"),
                )]],
            )
            .await?;
        }
        "usage_cap_clear" => {
            if account.pricing_mode != "usage" {
                alert(event, tr("reseller.cap_usage_only", &[])).await?;
                return Ok(true);
            }
            let (ok, msg) = set_reseller_usage_cap_by_admin(ctx, &account, None, sender).await?;
            alert(event, msg).await?;
            if ok {
                show_fresh_detail(event, user_id, code).await?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}
