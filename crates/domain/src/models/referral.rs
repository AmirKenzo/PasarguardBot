use crate::db::ColKind;

model! {
    ReferralSettings => "referral_settings", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        referral_enabled: bool = "referral_enabled", ColKind::Bool;
        referral_reward_amount: i64 = "referral_reward_amount", ColKind::Int;
        referral_bonus_amount: i64 = "referral_bonus_amount", ColKind::Int;
        referral_banner_text: Option<String> = "referral_banner_text", ColKind::Text;
        referral_reward_mode: String = "referral_reward_mode", ColKind::Text;
        referral_reward_percent: i64 = "referral_reward_percent", ColKind::Int;
        referral_reward_max: i64 = "referral_reward_max", ColKind::Int;
        referral_bonus_mode: String = "referral_bonus_mode", ColKind::Text;
        referral_bonus_percent: i64 = "referral_bonus_percent", ColKind::Int;
        referral_bonus_max: i64 = "referral_bonus_max", ColKind::Int;
        referral_reward_destination: String = "referral_reward_destination", ColKind::Text;
        referral_withdraw_enabled: bool = "referral_withdraw_enabled", ColKind::Bool;
        referral_withdraw_min: i64 = "referral_withdraw_min", ColKind::Int;
        referral_transfer_enabled: bool = "referral_transfer_enabled", ColKind::Bool;
    }
}

model! {
    ReferralReward => "referral_rewards", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        referrer_id: i64 = "referrer_id", ColKind::Int;
        referred_id: i64 = "referred_id", ColKind::Int;
        reward_amount: i64 = "reward_amount", ColKind::Int;
        bonus_amount: i64 = "bonus_amount", ColKind::Int;
        transaction_id: Option<i64> = "transaction_id", ColKind::Int;
        base_amount: Option<i64> = "base_amount", ColKind::Int;
        reward_percent: Option<i64> = "reward_percent", ColKind::Int;
        bonus_percent: Option<i64> = "bonus_percent", ColKind::Int;
        payout_id: Option<i64> = "payout_id", ColKind::Int;
        created_at: i64 = "created_at", ColKind::Int;
        status: String = "status", ColKind::Text;
    }
}

model! {
    ReferralPayout => "referral_payouts", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        user_id: i64 = "user_id", ColKind::Int;
        amount: i64 = "amount", ColKind::Int;
        method: String = "method", ColKind::Text;
        status: String = "status", ColKind::Text;
        card_number: Option<String> = "card_number", ColKind::Text;
        card_holder: Option<String> = "card_holder", ColKind::Text;
        admin_id: Option<i64> = "admin_id", ColKind::Int;
        admin_note: Option<String> = "admin_note", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
        reviewed_at: Option<i64> = "reviewed_at", ColKind::Int;
    }
}
