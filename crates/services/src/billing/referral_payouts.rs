use pgb_core::i18n::fa_with;
use pgb_domain::models::ReferralPayout;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::referral_payouts::PAYOUT_PAID;

use crate::Ctx;
use crate::reseller::notify::send_markdown;

pub fn format_card(card: Option<&str>) -> String {
    let card = card.unwrap_or("");
    let chars: Vec<char> = card.chars().collect();
    if chars.len() != 16 {
        return card.to_string();
    }
    chars
        .chunks(4)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

pub async fn notify_user_of_settlement(ctx: &Ctx, payout: &ReferralPayout) {
    let amount = fmt_int_commas(payout.amount);
    let text = if payout.status == PAYOUT_PAID {
        fa_with(
            "referral_reward.payout_paid",
            &[
                ("amount", &amount),
                ("card", &format_card(payout.card_number.as_deref())),
            ],
        )
    } else {
        fa_with("referral_reward.payout_rejected", &[("amount", &amount)])
    };
    if let Err(err) = send_markdown(ctx, payout.user_id, &text, None).await {
        tracing::warn!(
            "Could not notify user {} of referral payout {}: {err}",
            payout.user_id,
            payout.id
        );
    }
}
