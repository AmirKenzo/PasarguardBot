use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, tr};
use pgb_domain::format::ascii_digit;
use pgb_domain::models::{ReferralPayout, ReferralSettings};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::referral;
use pgb_domain::repo::referral_payouts::{
    self, EarningsSummary, PAYOUT_CARD, PAYOUT_PAID, PAYOUT_PENDING, PAYOUT_REJECTED, PAYOUT_WALLET,
};
use pgb_domain::repo::user::read_user;
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::billing::referral_payouts::{format_card, notify_user_of_settlement};
use pgb_services::billing::user_state::{delete_data_many, get_data_many, get_step, set_data_many, set_step};
use pgb_services::payments::support::log_type;
use serde_json::Value;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder,
    stop_propagation,
};
use crate::keyboards::markup::InlineButton;
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::offline_callback;
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};

pub const MODULE_NAME: &str = "user.referral_earnings";
pub const MODULE_ORDER: i32 = 990;
pub const MODULE_DESCRIPTION: &str = "Referral earnings: withdrawal and wallet transfer";

const STEP_CARD: &str = "refearn_card";
const STEP_HOLDER: &str = "refearn_holder";
const KEY_CARD: &str = "refearn_card_number";
const KEY_HOLDER: &str = "refearn_card_holder";
const CB_HOME: &str = "refearn";
const CB_WITHDRAW: &str = "refearn_withdraw";
const CB_WITHDRAW_CONFIRM: &str = "refearn_withdraw_confirm";
const CB_TRANSFER: &str = "refearn_transfer";
const CB_TRANSFER_CONFIRM: &str = "refearn_transfer_confirm";
const CB_BACK_TO_INVITE: &str = "referral_invite_friends";
const CB_ADMIN_PAID: &str = "refpay_paid:";
const CB_ADMIN_REJECT: &str = "refpay_reject:";
const CB_ADMIN_VIEW: &str = "refpay_view:";
const CB_PENDING_PAYOUTS: &str = "referral_pending_payouts";

const USER_CALLBACKS: [&str; 5] = [
    CB_HOME,
    CB_WITHDRAW,
    CB_WITHDRAW_CONFIRM,
    CB_TRANSFER,
    CB_TRANSFER_CONFIRM,
];

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_callback(
        CallbackFilter::new().func_sync(|event| USER_CALLBACKS.contains(&event.data_str().as_str())),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, offline_callback(user_callback)),
    )?;
    plugin.on_callback(CallbackFilter::new().func(admin_callback_filter), admin_callback)?;
    plugin.on_message(
        MessageFilter::new().incoming().func(step_filter),
        bot_is_offline(step_message),
    )?;
    Ok(())
}

struct Flags {
    withdraw_enabled: bool,
    transfer_enabled: bool,
    withdraw_min: i64,
}

impl Flags {
    fn from_settings(settings: Option<&ReferralSettings>) -> Self {
        Self {
            withdraw_enabled: settings.is_some_and(|s| s.referral_withdraw_enabled),
            transfer_enabled: settings.is_some_and(|s| s.referral_transfer_enabled),
            withdraw_min: settings.map_or(0, |s| s.referral_withdraw_min),
        }
    }
}

fn normalize_card_number(raw: &str) -> Option<String> {
    let digits: String = raw
        .chars()
        .map(ascii_digit)
        .filter(char::is_ascii_digit)
        .collect();
    (digits.len() == 16).then_some(digits)
}

fn earnings_text(flags: &Flags, summary: &EarningsSummary) -> String {
    let mut lines = vec![
        tr("referral.title", &[]),
        String::new(),
        tr(
            "referral.available",
            &[("amount", &fmt_int_commas(summary.available))],
        ),
    ];
    if summary.requested != 0 {
        lines.push(tr(
            "referral.requested",
            &[("amount", &fmt_int_commas(summary.requested))],
        ));
    }
    lines.extend([
        tr("referral.paid", &[("amount", &fmt_int_commas(summary.paid))]),
        tr(
            "referral.converted",
            &[("amount", &fmt_int_commas(summary.converted))],
        ),
        String::new(),
    ]);
    if flags.withdraw_enabled {
        lines.push(tr(
            "referral.withdraw_min",
            &[("amount", &fmt_int_commas(flags.withdraw_min))],
        ));
    }
    if flags.transfer_enabled {
        lines.push(tr("referral.convert_hint", &[]));
    }
    lines.push(String::new());
    lines.push(tr("referral.empty_hint", &[]));
    lines.join("\n")
}

fn earnings_buttons(flags: &Flags) -> Vec<Vec<InlineButton>> {
    let mut rows = Vec::new();
    if flags.withdraw_enabled {
        rows.push(vec![InlineButton::inline(
            tr("referral.withdraw_button", &[]),
            CB_WITHDRAW,
        )]);
    }
    if flags.transfer_enabled {
        rows.push(vec![InlineButton::inline(
            tr("referral.convert_button", &[]),
            CB_TRANSFER,
        )]);
    }
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        CB_BACK_TO_INVITE,
    )]);
    rows
}

async fn load_earnings(ctx: &Ctx, user_id: i64) -> (Flags, EarningsSummary) {
    let settings = referral::get_settings(&ctx.app.db).await;
    let summary = referral_payouts::earnings_summary(&ctx.app.db, user_id).await;
    (Flags::from_settings(settings.as_ref()), summary)
}

fn payout_text(payout: &ReferralPayout, user_label: &str, lang: &str) -> String {
    let i18n = I18n::global();
    let holder = payout
        .card_holder
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("—");
    let mut text = i18n.t(
        "admin_logs.payout_request",
        Some(lang),
        &[
            ("id", &payout.id),
            ("user", &user_label),
            ("user_id", &payout.user_id),
            ("amount", &fmt_int_commas(payout.amount)),
            ("card", &format_card(payout.card_number.as_deref())),
            ("holder", &holder),
        ],
    );
    text += &match payout.status.as_str() {
        PAYOUT_PENDING => i18n.t("admin_logs.payout_pending", Some(lang), &[]),
        PAYOUT_PAID => i18n.t("admin_logs.payout_paid", Some(lang), &[]),
        PAYOUT_REJECTED => i18n.t("admin_logs.payout_rejected", Some(lang), &[]),
        other => other.to_string(),
    };
    if let Some(admin_id) = payout.admin_id.filter(|id| *id != 0)
        && payout.status != PAYOUT_PENDING
    {
        text += &i18n.t(
            "admin_logs.payout_reviewed",
            Some(lang),
            &[("admin_id", &admin_id)],
        );
    }
    text
}

fn payout_admin_text(payout: &ReferralPayout, user_label: &str) -> String {
    payout_text(payout, user_label, DEFAULT_LANGUAGE)
}

fn payout_admin_buttons(payout: &ReferralPayout) -> Option<Vec<Vec<InlineButton>>> {
    if payout.status != PAYOUT_PENDING {
        return None;
    }
    Some(vec![vec![
        InlineButton::inline(
            tr("referral.paid_button", &[]),
            format!("{CB_ADMIN_PAID}{}", payout.id),
        ),
        InlineButton::inline(
            tr("referral.reject_button", &[]),
            format!("{CB_ADMIN_REJECT}{}", payout.id),
        ),
    ]])
}

async fn user_label(ctx: &Ctx, user_id: i64) -> String {
    match ctx.tg.get_user(user_id).await {
        Ok(entity) => {
            if let Some(username) = entity.username.filter(|s| !s.is_empty()) {
                return format!("@{username}");
            }
            let name = [entity.first_name, entity.last_name]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if name.is_empty() {
                user_id.to_string()
            } else {
                name
            }
        }
        Err(_) => user_id.to_string(),
    }
}

async fn notify_admins_of_payout(ctx: &Ctx, payout: &ReferralPayout) {
    let label = user_label(ctx, payout.user_id).await;
    let text = payout_admin_text(payout, &label);
    let log = LogText::new(text.clone(), payout_text(payout, &label, "en"));
    let buttons = payout_admin_buttons(payout);
    for admin_id in ctx.app.config.admin_ids.clone() {
        if let Err(err) = SendBuilder::new(ctx.tg.clone(), admin_id, text.clone())
            .buttons(buttons.as_ref())
            .send()
            .await
        {
            tracing::warn!(
                "Could not notify admin {admin_id} of referral payout {}: {err}",
                payout.id
            );
        }
    }
    ctx.enqueue_log_markdown(log_type::REFERRAL, log).await;
}

async fn current_balance(ctx: &Ctx, user_id: i64) -> i64 {
    read_user(&ctx.app.db, user_id)
        .await
        .ok()
        .flatten()
        .and_then(|user| user.amount)
        .unwrap_or(0)
}

fn back_rows() -> Vec<Vec<InlineButton>> {
    vec![vec![InlineButton::inline(
        tr("referral.back_button", &[]),
        CB_HOME,
    )]]
}

fn cancel_rows() -> Vec<Vec<InlineButton>> {
    vec![vec![InlineButton::inline(tr("common.cancel", &[]), CB_HOME)]]
}

async fn show_home(event: &CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let (flags, summary) = load_earnings(&ctx, event.sender_id()).await;
    let text = earnings_text(&flags, &summary);
    let buttons = earnings_buttons(&flags);
    if event
        .edit(text.clone())
        .buttons(buttons.clone())
        .send()
        .await
        .is_err()
    {
        event.respond(text).buttons(buttons).await?;
    }
    Ok(())
}

async fn reset_flow(ctx: &Ctx, user_id: i64) {
    delete_data_many(ctx, user_id, &[KEY_CARD, KEY_HOLDER]).await;
    let step = get_step(ctx, user_id).await;
    if matches!(step.as_deref(), Some(STEP_CARD) | Some(STEP_HOLDER)) {
        set_step(ctx, user_id, "home").await;
    }
}

async fn user_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let data = event.data_str();
    let (flags, summary) = load_earnings(&ctx, user_id).await;

    match data.as_str() {
        CB_HOME => {
            reset_flow(&ctx, user_id).await;
            event.answer().send().await?;
            show_home(&event).await?;
        }
        CB_WITHDRAW => {
            let min = flags.withdraw_min.max(1);
            if !flags.withdraw_enabled {
                event
                    .answer_alert(tr("referral.withdraw_off", &[]))
                    .send()
                    .await?;
            } else if referral_payouts::pending_payout(&ctx.app.db, user_id)
                .await
                .is_some()
            {
                event
                    .answer_alert(tr("referral.withdraw_pending", &[]))
                    .send()
                    .await?;
            } else if summary.available < min {
                event
                    .answer_alert(tr(
                        "referral.below_minimum",
                        &[
                            ("min", &fmt_int_commas(flags.withdraw_min)),
                            ("available", &fmt_int_commas(summary.available)),
                        ],
                    ))
                    .send()
                    .await?;
            } else {
                event.answer().send().await?;
                set_step(&ctx, user_id, STEP_CARD).await;
                event
                    .edit(tr(
                        "referral.ask_card",
                        &[("amount", &fmt_int_commas(summary.available))],
                    ))
                    .buttons(cancel_rows())
                    .send()
                    .await?;
            }
        }
        CB_WITHDRAW_CONFIRM => {
            let stored = get_data_many(&ctx, user_id, &[KEY_CARD, KEY_HOLDER]).await;
            let card = stored.get(KEY_CARD).and_then(Value::as_str).map(str::to_string);
            let holder = stored.get(KEY_HOLDER).and_then(Value::as_str).map(str::to_string);
            let (Some(card), Some(holder)) = (card, holder) else {
                event
                    .answer_alert(tr("referral.withdraw_expired", &[]))
                    .send()
                    .await?;
                reset_flow(&ctx, user_id).await;
                show_home(&event).await?;
                return stop_propagation();
            };
            if !flags.withdraw_enabled {
                event
                    .answer_alert(tr("referral.withdraw_expired", &[]))
                    .send()
                    .await?;
                reset_flow(&ctx, user_id).await;
                show_home(&event).await?;
                return stop_propagation();
            }
            let (payout, error) = referral_payouts::cash_out(
                &ctx.app.db,
                user_id,
                PAYOUT_CARD,
                flags.withdraw_min,
                Some(&card),
                Some(&holder),
            )
            .await;
            reset_flow(&ctx, user_id).await;
            let Some(payout) = payout else {
                event.answer_alert(error).send().await?;
                show_home(&event).await?;
                return stop_propagation();
            };
            event.answer().send().await?;
            event
                .edit(tr(
                    "referral.withdraw_sent",
                    &[
                        ("id", &payout.id),
                        ("amount", &fmt_int_commas(payout.amount)),
                        ("card", &format_card(payout.card_number.as_deref())),
                    ],
                ))
                .buttons(back_rows())
                .send()
                .await?;
            notify_admins_of_payout(&ctx, &payout).await;
        }
        CB_TRANSFER => {
            if !flags.transfer_enabled {
                event.answer_alert(tr("referral.convert_off", &[])).send().await?;
            } else if summary.available <= 0 {
                event
                    .answer_alert(tr("referral.nothing_to_convert", &[]))
                    .send()
                    .await?;
            } else {
                event.answer().send().await?;
                event
                    .edit(tr(
                        "referral.convert_confirm",
                        &[("amount", &fmt_int_commas(summary.available))],
                    ))
                    .buttons(vec![
                        vec![InlineButton::inline(
                            tr("referral.convert_yes_button", &[]),
                            CB_TRANSFER_CONFIRM,
                        )],
                        vec![InlineButton::inline(tr("common.cancel", &[]), CB_HOME)],
                    ])
                    .send()
                    .await?;
            }
        }
        CB_TRANSFER_CONFIRM => {
            if !flags.transfer_enabled {
                event.answer_alert(tr("referral.convert_off", &[])).send().await?;
                return Ok(());
            }
            let (payout, error) =
                referral_payouts::cash_out(&ctx.app.db, user_id, PAYOUT_WALLET, 0, None, None).await;
            let Some(payout) = payout else {
                event.answer_alert(error).send().await?;
                show_home(&event).await?;
                return stop_propagation();
            };
            event.answer().send().await?;
            let balance = current_balance(&ctx, user_id).await;
            event
                .edit(tr(
                    "referral.converted_done",
                    &[
                        ("amount", &fmt_int_commas(payout.amount)),
                        ("balance", &fmt_int_commas(balance)),
                    ],
                ))
                .buttons(back_rows())
                .send()
                .await?;
        }
        _ => {}
    }
    stop_propagation()
}

async fn step_filter(event: MessageEvent) -> bool {
    if !event.is_private() {
        return false;
    }
    let step = get_step(event.ctx(), event.sender_id()).await;
    matches!(step.as_deref(), Some(STEP_CARD) | Some(STEP_HOLDER))
}

async fn step_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let text = event.raw_text().trim().to_string();
    let step = get_step(&ctx, user_id).await;

    if step.as_deref() == Some(STEP_CARD) {
        let Some(card) = normalize_card_number(&text) else {
            event
                .respond(tr("referral.card_invalid", &[]))
                .buttons(cancel_rows())
                .await?;
            return stop_propagation();
        };
        set_data_many(&ctx, user_id, &[(KEY_CARD, Value::String(card))], None).await;
        set_step(&ctx, user_id, STEP_HOLDER).await;
        event
            .respond(tr("referral.ask_holder", &[]))
            .buttons(cancel_rows())
            .await?;
        return stop_propagation();
    }

    let holder = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let holder_len = holder.chars().count();
    if !(3..=60).contains(&holder_len) {
        event
            .respond(tr("referral.holder_invalid", &[]))
            .buttons(cancel_rows())
            .await?;
        return stop_propagation();
    }
    let stored = get_data_many(&ctx, user_id, &[KEY_CARD]).await;
    let Some(card) = stored.get(KEY_CARD).and_then(Value::as_str).map(str::to_string) else {
        reset_flow(&ctx, user_id).await;
        event
            .respond(tr("referral.withdraw_expired", &[]))
            .buttons(back_rows())
            .await?;
        return stop_propagation();
    };
    set_data_many(
        &ctx,
        user_id,
        &[(KEY_HOLDER, Value::String(holder.clone()))],
        None,
    )
    .await;
    set_step(&ctx, user_id, "home").await;
    let (_, summary) = load_earnings(&ctx, user_id).await;
    event
        .respond(tr(
            "referral.withdraw_confirm",
            &[
                ("amount", &fmt_int_commas(summary.available)),
                ("card", &format_card(Some(&card))),
                ("holder", &holder),
            ],
        ))
        .buttons(vec![
            vec![InlineButton::inline(
                tr("referral.withdraw_submit_button", &[]),
                CB_WITHDRAW_CONFIRM,
            )],
            vec![InlineButton::inline(tr("common.cancel", &[]), CB_HOME)],
        ])
        .await?;
    stop_propagation()
}

async fn admin_callback_filter(event: CallbackEvent) -> bool {
    if !event.bot().is_admin(event.sender_id()) {
        return false;
    }
    let data = event.data_str();
    data.starts_with(CB_ADMIN_PAID) || data.starts_with(CB_ADMIN_REJECT) || data.starts_with(CB_ADMIN_VIEW)
}

async fn admin_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let data = event.data_str();
    let paid = data.starts_with(CB_ADMIN_PAID);
    let raw_id = data.split_once(':').map_or("", |(_, id)| id);
    if raw_id.is_empty() || !raw_id.chars().all(|c| c.is_ascii_digit()) {
        event.answer_alert(tr("referral.invalid_id", &[])).send().await?;
        return stop_propagation();
    }
    let payout_id: i64 = raw_id.parse().unwrap_or_default();

    if data.starts_with(CB_ADMIN_VIEW) {
        let Some(payout) = referral_payouts::get_payout(&ctx.app.db, payout_id).await else {
            event
                .answer_alert(tr("errors.payout_not_found", &[]))
                .send()
                .await?;
            return stop_propagation();
        };
        event.answer().send().await?;
        let mut buttons = payout_admin_buttons(&payout).unwrap_or_default();
        buttons.push(vec![InlineButton::inline(
            tr("common.back_to_list", &[]),
            CB_PENDING_PAYOUTS,
        )]);
        let text = payout_admin_text(&payout, &user_label(&ctx, payout.user_id).await);
        event.edit(text).buttons(buttons).send().await?;
        return stop_propagation();
    }

    let (payout, error) =
        referral_payouts::settle(&ctx.app.db, payout_id, event.sender_id(), paid, None).await;
    let Some(payout) = payout else {
        event.answer_alert(error).send().await?;
        return stop_propagation();
    };
    let text = payout_admin_text(&payout, &user_label(&ctx, payout.user_id).await);
    let _ = event
        .edit(text)
        .buttons(payout_admin_buttons(&payout).unwrap_or_default())
        .send()
        .await;
    if !error.is_empty() {
        // Another admin settled it first; this copy just catches up.
        event.answer_alert(error).send().await?;
        return stop_propagation();
    }
    let answer = if paid {
        tr("referral.payout_saved", &[])
    } else {
        tr("referral.payout_rejected", &[])
    };
    event.answer().message(answer).send().await?;
    notify_user_of_settlement(&ctx, &payout).await;
    stop_propagation()
}
