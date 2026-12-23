use pgb_core::i18n::{DEFAULT_LANGUAGE, is_text, tr, with_language};
use pgb_domain::db::SqlValue;
use pgb_domain::language::user_language;
use pgb_domain::models::ReferralSettings;
use pgb_domain::pyfmt::{fmt_int_commas, py_strip};
use pgb_domain::repo::referral::{
    get_referral_count, get_referral_settings, get_total_referral_earnings, get_user_referral_stats,
    update_settings,
};
use pgb_domain::repo::referral_payouts::{PAYOUT_PENDING, earnings_summary, list_payouts};
use pgb_domain::repo::user::count_referred_users;
use pgb_services::Ctx;
use pgb_services::billing::referral_start::build_referral_start_param;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation,
};
use crate::keyboards::balance::balance_back_home_button;
use crate::keyboards::common::styled_copy_button;
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::PluginContext;
use crate::shared::utils::pytext::{digits_to_i64, py_isdigit};
use crate::state;

pub const REFERRAL_ADMIN_CALLBACKS: [&str; 17] = [
    "toggle_referral_system",
    "change_referral_reward",
    "change_referral_bonus",
    "change_referral_banner",
    "toggle_referral_reward_mode",
    "change_referral_bonus_max",
    "change_referral_bonus_percent",
    "toggle_referral_bonus_mode",
    "change_referral_percent",
    "change_referral_max",
    "toggle_referral_destination",
    "toggle_referral_withdraw",
    "toggle_referral_transfer",
    "change_referral_withdraw_min",
    "referral_pending_payouts",
    "referral_stats",
    "back_to_referral_management",
];

pub const REFERRAL_USER_CALLBACKS: [&str; 2] = ["referral_invite_friends", "my_referral_stats"];

pub const REFERRAL_ADMIN_STEPS: [&str; 8] = [
    "change_referral_percent",
    "change_referral_max",
    "change_referral_bonus_percent",
    "change_referral_bonus_max",
    "change_referral_reward",
    "change_referral_bonus",
    "change_referral_banner",
    "change_referral_withdraw_min",
];

const REWARD_MODE_FIXED: &str = "fixed";
const REWARD_MODE_PERCENT: &str = "percent";
const REWARD_PERCENT_MIN: i64 = 1;
const REWARD_PERCENT_MAX: i64 = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Reward,
    Bonus,
}

impl Side {
    fn key(self) -> &'static str {
        match self {
            Self::Reward => "reward",
            Self::Bonus => "bonus",
        }
    }

    fn label(self) -> String {
        match self {
            Self::Reward => tr("admin_referral.reward", &[]),
            Self::Bonus => tr("admin_referral.bonus", &[]),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Reward => "💰",
            Self::Bonus => "🎁",
        }
    }

    fn mode_toggle(self) -> &'static str {
        match self {
            Self::Reward => "toggle_referral_reward_mode",
            Self::Bonus => "toggle_referral_bonus_mode",
        }
    }

    fn percent_step(self) -> &'static str {
        match self {
            Self::Reward => "change_referral_percent",
            Self::Bonus => "change_referral_bonus_percent",
        }
    }

    fn max_step(self) -> &'static str {
        match self {
            Self::Reward => "change_referral_max",
            Self::Bonus => "change_referral_bonus_max",
        }
    }

    fn fixed_step(self) -> &'static str {
        match self {
            Self::Reward => "change_referral_reward",
            Self::Bonus => "change_referral_bonus",
        }
    }

    fn mode(self, settings: &ReferralSettings) -> &str {
        match self {
            Self::Reward => &settings.referral_reward_mode,
            Self::Bonus => &settings.referral_bonus_mode,
        }
    }

    fn amount(self, settings: &ReferralSettings) -> i64 {
        match self {
            Self::Reward => settings.referral_reward_amount,
            Self::Bonus => settings.referral_bonus_amount,
        }
    }

    fn percent(self, settings: &ReferralSettings) -> i64 {
        match self {
            Self::Reward => settings.referral_reward_percent,
            Self::Bonus => settings.referral_bonus_percent,
        }
    }

    fn max(self, settings: &ReferralSettings) -> i64 {
        match self {
            Self::Reward => settings.referral_reward_max,
            Self::Bonus => settings.referral_bonus_max,
        }
    }
}

const SIDES: [Side; 2] = [Side::Reward, Side::Bonus];

fn side_for(data: &str, pick: fn(Side) -> &'static str) -> Option<Side> {
    SIDES.into_iter().find(|side| pick(*side) == data)
}

fn referral_side_mode(settings: &ReferralSettings, side: Side) -> &'static str {
    if side.mode(settings) == REWARD_MODE_PERCENT {
        REWARD_MODE_PERCENT
    } else {
        REWARD_MODE_FIXED
    }
}

fn is_percent(settings: &ReferralSettings, side: Side) -> bool {
    referral_side_mode(settings, side) == REWARD_MODE_PERCENT
}

fn describe_referral_side(settings: &ReferralSettings, side: Side) -> String {
    if !is_percent(settings, side) {
        return tr(
            "plan_buttons.price_toman",
            &[("price", &fmt_int_commas(side.amount(settings)))],
        );
    }
    let percent = side.percent(settings);
    let cap = side.max(settings);
    if cap > 0 {
        return tr(
            "admin_referral.percent_of_first_purchase_capped",
            &[("percent", &percent), ("cap", &fmt_int_commas(cap))],
        );
    }
    tr(
        "admin_referral.percent_of_first_purchase",
        &[("percent", &percent)],
    )
}

fn earnings_enabled(settings: &ReferralSettings) -> bool {
    settings.referral_reward_destination == "earnings"
}

fn back_row() -> Vec<InlineButton> {
    vec![InlineButton::inline(
        tr("common.back", &[]),
        "back_to_referral_management",
    )]
}

fn back_to_management() -> InlineRows {
    vec![vec![InlineButton::inline(
        tr("admin_referral.back_to_management_button", &[]),
        "back_to_referral_management",
    )]]
}

fn side_lines(settings: &ReferralSettings, side: Side) -> Vec<String> {
    let percent_mode = is_percent(settings, side);
    let mut lines = vec![
        format!(
            "{} **{}:** {}",
            side.icon(),
            side.label(),
            describe_referral_side(settings, side)
        ),
        tr(
            if percent_mode {
                "admin_referral.kind_percent"
            } else {
                "admin_referral.kind_fixed"
            },
            &[],
        ),
    ];
    if percent_mode {
        let cap = side.max(settings);
        lines.push(if cap > 0 {
            tr("admin_referral.cap", &[("cap", &fmt_int_commas(cap))])
        } else {
            tr("admin_referral.no_cap", &[])
        });
    }
    lines
}

fn earnings_lines(settings: &ReferralSettings) -> Vec<String> {
    if !earnings_enabled(settings) {
        return vec![tr("admin_referral.wallet_destination", &[])];
    }
    let state = |enabled: bool| {
        tr(
            if enabled {
                "common.active"
            } else {
                "common.inactive"
            },
            &[],
        )
    };
    vec![tr(
        "admin_referral.earnings_destination",
        &[
            ("withdraw", &state(settings.referral_withdraw_enabled)),
            ("minimum", &fmt_int_commas(settings.referral_withdraw_min)),
            ("transfer", &state(settings.referral_transfer_enabled)),
        ],
    )]
}

pub fn referral_management_message(settings: &ReferralSettings) -> String {
    let status = if settings.referral_enabled {
        tr("admin_referral.status_on", &[])
    } else {
        tr("admin_referral.status_off", &[])
    };
    let mut lines = vec![
        tr("admin_referral.title", &[]),
        String::new(),
        tr("admin_referral.status", &[("status", &status)]),
        String::new(),
    ];
    lines.extend(side_lines(settings, Side::Reward));
    lines.push(String::new());
    lines.extend(side_lines(settings, Side::Bonus));
    lines.push(String::new());
    lines.extend(earnings_lines(settings));
    lines.push(String::new());
    lines.push(tr("admin_referral.footer", &[]));
    lines.join("\n")
}

fn side_buttons(settings: &ReferralSettings, side: Side) -> InlineRows {
    let percent_mode = is_percent(settings, side);
    let label = side.label();
    let mut rows = vec![vec![InlineButton::inline(
        tr(
            if percent_mode {
                "admin_referral.mode_button_percent"
            } else {
                "admin_referral.mode_button_fixed"
            },
            &[("label", &label)],
        ),
        side.mode_toggle(),
    )]];
    if percent_mode {
        rows.push(vec![
            InlineButton::inline(
                tr("admin_referral.percent_button", &[("label", &label)]),
                side.percent_step(),
            ),
            InlineButton::inline(
                tr("admin_referral.cap_button", &[("label", &label)]),
                side.max_step(),
            ),
        ]);
    } else {
        rows.push(vec![InlineButton::inline(
            tr(
                "admin_referral.amount_button",
                &[("icon", &side.icon()), ("label", &label)],
            ),
            side.fixed_step(),
        )]);
    }
    rows
}

fn earnings_buttons(settings: &ReferralSettings) -> InlineRows {
    let enabled = earnings_enabled(settings);
    let mut rows = vec![vec![InlineButton::inline(
        tr(
            if enabled {
                "admin_referral.destination_button_earnings"
            } else {
                "admin_referral.destination_button_wallet"
            },
            &[],
        ),
        "toggle_referral_destination",
    )]];
    if enabled {
        let mark = |on: bool| if on { "✅" } else { "❌" };
        rows.push(vec![
            InlineButton::inline(
                tr(
                    "admin_referral.withdraw_button",
                    &[(
                        "referral_withdraw_enabled",
                        &mark(settings.referral_withdraw_enabled),
                    )],
                ),
                "toggle_referral_withdraw",
            ),
            InlineButton::inline(
                tr(
                    "admin_referral.transfer_button",
                    &[(
                        "referral_transfer_enabled",
                        &mark(settings.referral_transfer_enabled),
                    )],
                ),
                "toggle_referral_transfer",
            ),
        ]);
        rows.push(vec![InlineButton::inline(
            tr("admin_referral.withdraw_min_button", &[]),
            "change_referral_withdraw_min",
        )]);
    }
    rows.push(vec![InlineButton::inline(
        tr("admin_referral.pending_payouts_button", &[]),
        "referral_pending_payouts",
    )]);
    rows
}

pub fn referral_management_buttons(settings: &ReferralSettings) -> InlineRows {
    let mut rows = vec![vec![InlineButton::inline(
        tr(
            if settings.referral_enabled {
                "admin_referral.turn_off_button"
            } else {
                "admin_referral.turn_on_button"
            },
            &[],
        ),
        "toggle_referral_system",
    )]];
    rows.extend(side_buttons(settings, Side::Reward));
    rows.extend(side_buttons(settings, Side::Bonus));
    rows.extend(earnings_buttons(settings));
    rows.push(vec![InlineButton::inline(
        tr("admin_referral.banner_button", &[]),
        "change_referral_banner",
    )]);
    rows.push(vec![InlineButton::inline(
        tr("admin_referral.stats_button", &[]),
        "referral_stats",
    )]);
    rows.push(vec![InlineButton::inline(
        tr("common.back_to_panel", &[]),
        "back_to_admin_panel",
    )]);
    rows
}

async fn updated_settings(ctx: &Ctx, values: Vec<(&str, SqlValue)>) -> anyhow::Result<ReferralSettings> {
    update_settings(&ctx.app.db, values)
        .await
        .ok_or_else(|| anyhow::anyhow!("referral settings update failed"))
}

async fn edit_management(event: &CallbackEvent, settings: &ReferralSettings) -> HandlerResult {
    event
        .edit(referral_management_message(settings))
        .buttons(referral_management_buttons(settings))
        .await?;
    Ok(())
}

async fn invite_friends(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let settings = get_referral_settings(&ctx.app.db).await;
    let Some(settings) = settings.filter(|settings| settings.referral_enabled) else {
        event
            .edit(tr("admin_referral.disabled_for_users", &[]))
            .buttons(vec![vec![InlineButton::inline(
                tr("common.back", &[]),
                "back_to_balance",
            )]])
            .await?;
        return Ok(());
    };
    let bot_username = event.client().get_me().await?.username.unwrap_or_default();
    let referral_param = build_referral_start_param(ctx.app.config.bot_token.expose(), event.sender_id())?;
    let referral_link = format!("https://t.me/{bot_username}?start={referral_param}");
    let banner_text = settings
        .referral_banner_text
        .clone()
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| tr("referral.default_banner", &[]));
    let referral_message = banner_text
        .replace("{referral_link}", &referral_link)
        .replace(
            "{referral_reward}",
            &describe_referral_side(&settings, Side::Reward),
        )
        .replace(
            "{referral_bonus}",
            &describe_referral_side(&settings, Side::Bonus),
        )
        .replace(
            "{referral_reward_amount}",
            &fmt_int_commas(settings.referral_reward_amount),
        )
        .replace(
            "{referral_bonus_amount}",
            &fmt_int_commas(settings.referral_bonus_amount),
        );
    let mut rows: InlineRows = vec![
        vec![styled_copy_button(
            tr("admin_referral.copy_link_button", &[]),
            referral_link.as_str(),
            None,
        )],
        vec![InlineButton::inline(
            tr("admin_referral.my_stats_button", &[]),
            "my_referral_stats",
        )],
    ];
    let summary = earnings_summary(&ctx.app.db, event.sender_id()).await;
    if earnings_enabled(&settings) || summary.available != 0 || summary.requested != 0 {
        rows.push(vec![InlineButton::inline(
            tr("admin_referral.earnings_button", &[]),
            "refearn",
        )]);
    }
    rows.push(vec![balance_back_home_button(ctx).await]);
    event.edit(referral_message).buttons(rows).await?;
    Ok(())
}

async fn my_referral_stats(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_stats = get_user_referral_stats(db, event.sender_id()).await;
    let settings = get_referral_settings(db)
        .await
        .ok_or_else(|| anyhow::anyhow!("referral settings unavailable"))?;
    let (referred_users, completed_users) = count_referred_users(db, event.sender_id()).await;
    let pending_users = referred_users - completed_users;
    let stats_message = tr(
        "admin_referral.my_stats",
        &[
            ("successful", &user_stats.referral_count),
            ("earnings", &fmt_int_commas(user_stats.total_earnings)),
            ("reward", &describe_referral_side(&settings, Side::Reward)),
            ("bonus", &describe_referral_side(&settings, Side::Bonus)),
            ("completed_users", &completed_users),
            ("pending_users", &pending_users),
            ("total", &referred_users),
        ],
    );
    event
        .edit(stats_message)
        .buttons(vec![vec![InlineButton::inline(
            tr("common.back", &[]),
            "referral_invite_friends",
        )]])
        .await?;
    Ok(())
}

async fn handle_referral_callbacks(event: &CallbackEvent, data: &str) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();

    if data == "toggle_referral_system" {
        match get_referral_settings(db).await {
            Some(settings) => {
                let new_status = !settings.referral_enabled;
                update_settings(db, vec![("referral_enabled", new_status.into())]).await;
                let result = if new_status {
                    "admin_referral.turned_on"
                } else {
                    "admin_referral.turned_off"
                };
                event.edit(tr(result, &[])).buttons(back_to_management()).await?;
            }
            None => event.edit(tr("admin_referral.toggle_failed", &[])).await?,
        }
    } else if let Some(side) = side_for(data, Side::mode_toggle) {
        let Some(settings) = get_referral_settings(db).await else {
            event
                .answer_alert(tr("admin_referral.settings_failed", &[]))
                .await?;
            return Ok(());
        };
        let new_mode = if is_percent(&settings, side) {
            REWARD_MODE_FIXED
        } else {
            REWARD_MODE_PERCENT
        };
        let field = format!("referral_{}_mode", side.key());
        let settings = updated_settings(ctx, vec![(field.as_str(), new_mode.into())]).await?;
        edit_management(event, &settings).await?;
        let result = if new_mode == REWARD_MODE_PERCENT {
            "admin_referral.mode_set_percent"
        } else {
            "admin_referral.mode_set_fixed"
        };
        let _ = event.answer_text(tr(result, &[("label", &side.label())])).await;
    } else if matches!(
        data,
        "toggle_referral_destination" | "toggle_referral_withdraw" | "toggle_referral_transfer"
    ) {
        let Some(settings) = get_referral_settings(db).await else {
            event
                .answer_alert(tr("admin_referral.settings_failed", &[]))
                .await?;
            return Ok(());
        };
        let update: (&str, SqlValue) = match data {
            "toggle_referral_destination" => (
                "referral_reward_destination",
                if earnings_enabled(&settings) {
                    "wallet"
                } else {
                    "earnings"
                }
                .into(),
            ),
            "toggle_referral_withdraw" => (
                "referral_withdraw_enabled",
                (!settings.referral_withdraw_enabled).into(),
            ),
            _ => (
                "referral_transfer_enabled",
                (!settings.referral_transfer_enabled).into(),
            ),
        };
        let settings = updated_settings(ctx, vec![update]).await?;
        edit_management(event, &settings).await?;
        let _ = event.answer_text(tr("admin_referral.saved", &[])).await;
    } else if data == "change_referral_withdraw_min" {
        event
            .edit(tr("admin_referral.withdraw_min_prompt", &[]))
            .buttons(vec![back_row()])
            .await?;
        state::set_step(ctx, user_id, data).await;
    } else if data == "referral_pending_payouts" {
        let (payouts, total) = list_payouts(db, Some(PAYOUT_PENDING), 1, 20).await;
        let text = if payouts.is_empty() {
            tr("admin_referral.no_pending_payouts", &[])
        } else {
            tr("admin_referral.pending_payouts", &[("total", &total)])
        };
        let mut rows: InlineRows = payouts
            .iter()
            .map(|payout| {
                vec![InlineButton::inline(
                    tr(
                        "admin_referral.payout_button",
                        &[
                            ("id", &payout.id),
                            ("amount", &fmt_int_commas(payout.amount)),
                            ("user_id", &payout.user_id),
                        ],
                    ),
                    format!("refpay_view:{}", payout.id),
                )]
            })
            .collect();
        rows.push(back_row());
        event.edit(text).buttons(rows).await?;
    } else if let Some(side) = side_for(data, Side::percent_step) {
        event
            .edit(tr(
                "admin_referral.percent_prompt",
                &[
                    ("label", &side.label()),
                    ("min", &REWARD_PERCENT_MIN),
                    ("max", &REWARD_PERCENT_MAX),
                ],
            ))
            .buttons(vec![back_row()])
            .await?;
        state::set_step(ctx, user_id, data).await;
    } else if let Some(side) = side_for(data, Side::max_step) {
        event
            .edit(tr("admin_referral.cap_prompt", &[("label", &side.label())]))
            .buttons(vec![back_row()])
            .await?;
        state::set_step(ctx, user_id, data).await;
    } else if let Some(side) = side_for(data, Side::fixed_step) {
        event
            .edit(tr(
                "admin_referral.amount_prompt",
                &[("icon", &side.icon()), ("label", &side.label())],
            ))
            .buttons(vec![back_row()])
            .await?;
        state::set_step(ctx, user_id, data).await;
    } else if data == "change_referral_banner" {
        event
            .edit(tr("admin_referral.banner_prompt", &[]))
            .buttons(vec![back_row()])
            .await?;
        state::set_step(ctx, user_id, "change_referral_banner").await;
    } else if data == "referral_stats" {
        let total_rewards = get_total_referral_earnings(db, user_id).await;
        let total_referrals = get_referral_count(db, user_id).await;
        let stats_text = tr(
            "admin_referral.stats",
            &[
                ("earnings", &fmt_int_commas(total_rewards)),
                ("count", &fmt_int_commas(total_referrals)),
            ],
        );
        event.edit(stats_text).buttons(vec![back_row()]).await?;
    } else if data == "back_to_referral_management" {
        match get_referral_settings(db).await {
            Some(settings) => edit_management(event, &settings).await?,
            None => event.edit(tr("admin_referral.settings_failed", &[])).await?,
        }
    } else if data == "referral_invite_friends" {
        invite_friends(event).await?;
    } else if data == "my_referral_stats" {
        my_referral_stats(event).await?;
    }
    Ok(())
}

fn referral_callback_filter(event: &CallbackEvent) -> bool {
    let data = event.data_str();
    if REFERRAL_USER_CALLBACKS.contains(&data.as_str()) {
        return true;
    }
    REFERRAL_ADMIN_CALLBACKS.contains(&data.as_str()) && event.bot().is_admin(event.sender_id())
}

async fn callback_referral(event: CallbackEvent) -> HandlerResult {
    let data = event.data_str();
    let lang = if REFERRAL_USER_CALLBACKS.contains(&data.as_str()) {
        user_language(&event.ctx().app, event.sender_id()).await
    } else {
        DEFAULT_LANGUAGE
    };
    with_language(lang, handle_referral_callbacks(&event, &data)).await?;
    stop_propagation()
}

async fn referral_admin_message_filter(event: MessageEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) {
        return false;
    }
    if is_text("admin_menu.referral", py_strip(event.text())) {
        return true;
    }
    state::get_step(event.ctx(), event.sender_id())
        .await
        .is_some_and(|step| REFERRAL_ADMIN_STEPS.contains(&step.as_str()))
}

fn parse_digits(msg: &str) -> Option<i64> {
    if py_isdigit(msg) { digits_to_i64(msg) } else { None }
}

async fn message_handler_referral_admin(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let user_id = event.sender_id();
    let msg = py_strip(event.text()).to_string();
    let step = state::get_step(ctx, user_id).await.unwrap_or_default();

    if is_text("admin_menu.referral", &msg) {
        match get_referral_settings(db).await {
            Some(settings) => {
                event
                    .respond(referral_management_message(&settings))
                    .buttons(referral_management_buttons(&settings))
                    .await?;
            }
            None => {
                event.respond(tr("admin_referral.settings_failed", &[])).await?;
            }
        }
        return stop_propagation();
    }

    if let Some(side) = side_for(&step, Side::percent_step) {
        let Some(percent) =
            parse_digits(&msg).filter(|p| (REWARD_PERCENT_MIN..=REWARD_PERCENT_MAX).contains(p))
        else {
            event
                .respond(tr(
                    "admin_referral.percent_range",
                    &[("min", &REWARD_PERCENT_MIN), ("max", &REWARD_PERCENT_MAX)],
                ))
                .await?;
            return stop_propagation();
        };
        let field = format!("referral_{}_percent", side.key());
        update_settings(db, vec![(field.as_str(), percent.into())]).await;
        event
            .respond(tr(
                "admin_referral.percent_set",
                &[("label", &side.label()), ("percent", &percent)],
            ))
            .buttons(back_to_management())
            .await?;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    if let Some(side) = side_for(&step, Side::max_step) {
        let Some(cap) = parse_digits(&msg) else {
            event.respond(tr("admin_referral.cap_digits_only", &[])).await?;
            return stop_propagation();
        };
        let result = if cap == 0 {
            "admin_referral.cap_removed"
        } else {
            "admin_referral.cap_set"
        };
        let field = format!("referral_{}_max", side.key());
        update_settings(db, vec![(field.as_str(), cap.into())]).await;
        event
            .respond(tr(
                result,
                &[("label", &side.label()), ("cap", &fmt_int_commas(cap))],
            ))
            .buttons(back_to_management())
            .await?;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    if let Some(side) = side_for(&step, Side::fixed_step) {
        let Some(amount) = parse_digits(&msg) else {
            event
                .respond(tr("admin_referral.amount_digits_only", &[]))
                .await?;
            return stop_propagation();
        };
        let field = format!("referral_{}_amount", side.key());
        update_settings(db, vec![(field.as_str(), amount.into())]).await;
        event
            .respond(tr(
                "admin_referral.amount_set",
                &[("label", &side.label()), ("amount", &fmt_int_commas(amount))],
            ))
            .buttons(back_to_management())
            .await?;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    if step == "change_referral_withdraw_min" {
        let Some(minimum) = parse_digits(&msg) else {
            event.respond(tr("admin_referral.digits_only", &[])).await?;
            return stop_propagation();
        };
        update_settings(db, vec![("referral_withdraw_min", minimum.into())]).await;
        event
            .respond(tr(
                "admin_referral.withdraw_min_set",
                &[("amount", &fmt_int_commas(minimum))],
            ))
            .buttons(back_to_management())
            .await?;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    if step == "change_referral_banner" && !msg.is_empty() {
        update_settings(db, vec![("referral_banner_text", msg.as_str().into())]).await;
        event
            .respond(tr("admin_referral.banner_saved", &[]))
            .buttons(back_to_management())
            .await?;
        state::set_step(ctx, user_id, "panel").await;
        return stop_propagation();
    }

    Ok(())
}

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    let admins = kenzo.ctx().app.config.admin_ids.clone();
    kenzo.on_message(
        MessageFilter::new()
            .incoming()
            .from_users(admins)
            .func(referral_admin_message_filter),
        message_handler_referral_admin,
    )?;
    kenzo.on_callback(
        CallbackFilter::new().func_sync(referral_callback_filter),
        callback_referral,
    )?;
    Ok(())
}
