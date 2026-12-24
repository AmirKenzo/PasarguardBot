use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_core::time::local_now;
use pgb_domain::models::ReferralSettings;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::referral::{self, RewardOverrides};
use pgb_telegram::ParseMode;

use crate::payments::support::{log_type, send_text};
use crate::{Ctx, LogText};

const PERCENT_MAX: i64 = 100;

struct Quote {
    amount: i64,
    base_amount: Option<i64>,
    percent: Option<i64>,
}

fn compute_side(mode: &str, amount: i64, percent: i64, max: i64, paid_amount: i64) -> Quote {
    if mode != "percent" {
        return Quote {
            amount: amount.max(0),
            base_amount: None,
            percent: None,
        };
    }
    let percent = percent.clamp(0, PERCENT_MAX);
    let base = paid_amount.max(0);
    let mut earned = base * percent / 100;
    if max > 0 {
        earned = earned.min(max);
    }
    Quote {
        amount: earned,
        base_amount: Some(base),
        percent: Some(percent),
    }
}

fn reward_quote(settings: &ReferralSettings, paid_amount: i64) -> Quote {
    compute_side(
        &settings.referral_reward_mode,
        settings.referral_reward_amount,
        settings.referral_reward_percent,
        settings.referral_reward_max,
        paid_amount,
    )
}

fn bonus_quote(settings: &ReferralSettings, paid_amount: i64) -> Quote {
    compute_side(
        &settings.referral_bonus_mode,
        settings.referral_bonus_amount,
        settings.referral_bonus_percent,
        settings.referral_bonus_max,
        paid_amount,
    )
}

fn how(quote: &Quote, lang: &str) -> String {
    let Some(percent) = quote.percent else {
        return String::new();
    };
    let base = fmt_int_commas(quote.base_amount.unwrap_or(0));
    I18n::global().t(
        "admin_logs.referral_percent",
        Some(lang),
        &[("percent", &percent), ("base", &base)],
    )
}

pub async fn process_referral_reward_payout(ctx: &Ctx, referrer_id: i64, referred_id: i64, paid_amount: i64) {
    if let Err(err) = payout(ctx, referrer_id, referred_id, paid_amount).await {
        tracing::error!("Error processing referral rewards: {err:#}");
    }
}

async fn payout(ctx: &Ctx, referrer_id: i64, referred_id: i64, paid_amount: i64) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let Some(settings) = referral::get_referral_settings(db)
        .await
        .filter(|s| s.referral_enabled)
    else {
        return Ok(());
    };
    let reward = reward_quote(&settings, paid_amount);
    let bonus = bonus_quote(&settings, paid_amount);
    let (ok, _reason) = referral::process_referral_reward(
        db,
        referrer_id,
        referred_id,
        None,
        RewardOverrides {
            reward_amount: Some(reward.amount),
            bonus_amount: Some(bonus.amount),
            base_amount: reward.base_amount.or(bonus.base_amount),
            reward_percent: reward.percent,
            bonus_percent: bonus.percent,
        },
    )
    .await;
    if !ok {
        return Ok(());
    }

    if reward.amount > 0 {
        let bonus_line = if bonus.amount > 0 {
            fa_with(
                "referral_reward.invitee_gift",
                &[("amount", &fmt_int_commas(bonus.amount))],
            )
        } else {
            String::new()
        };
        let place = if settings.referral_reward_destination == "earnings" {
            fa("referral_reward.to_earnings")
        } else {
            fa("referral_reward.to_wallet")
        };
        let amount = fmt_int_commas(reward.amount);
        let message = fa_with(
            "referral_reward.earned",
            &[
                ("amount", &amount),
                ("user_id", &referred_id),
                ("percent", &how(&reward, DEFAULT_LANGUAGE)),
                ("gift", &bonus_line),
                ("place", &place),
            ],
        );
        send_text(ctx, referrer_id, &message, ParseMode::CustomMarkdown, None).await?;
    }

    let time = local_now().format("%Y-%m-%d %H:%M:%S").to_string();
    let render = |lang: &str| {
        I18n::global().t(
            "admin_logs.referral_reward",
            Some(lang),
            &[
                ("referrer_id", &referrer_id),
                ("user_id", &referred_id),
                ("reward", &fmt_int_commas(reward.amount)),
                ("reward_percent", &how(&reward, lang)),
                ("gift", &fmt_int_commas(bonus.amount)),
                ("gift_percent", &how(&bonus, lang)),
                ("time", &time),
            ],
        )
    };
    let log = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(referred_id);
    ctx.enqueue_log_markdown(log_type::REFERRAL, log).await;

    if bonus.amount > 0 {
        let amount = fmt_int_commas(bonus.amount);
        let message = fa_with(
            "referral_reward.gift_received",
            &[
                ("amount", &amount),
                ("referrer_id", &referrer_id),
                ("percent", &how(&bonus, DEFAULT_LANGUAGE)),
            ],
        );
        send_text(ctx, referred_id, &message, ParseMode::CustomMarkdown, None).await?;
    }
    Ok(())
}
