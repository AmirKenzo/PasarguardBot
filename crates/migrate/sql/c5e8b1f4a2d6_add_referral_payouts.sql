CREATE TABLE referral_payouts (
    id BIGINT NOT NULL AUTO_INCREMENT,
    user_id BIGINT NOT NULL,
    amount BIGINT NOT NULL,
    method VARCHAR(10) NOT NULL,
    status VARCHAR(20) NOT NULL,
    card_number VARCHAR(32),
    card_holder VARCHAR(100),
    admin_id BIGINT,
    admin_note TEXT,
    created_at BIGINT NOT NULL,
    reviewed_at BIGINT,
    PRIMARY KEY (id)
);

CREATE INDEX ix_refpayouts_user ON referral_payouts (user_id);
CREATE INDEX ix_refpayouts_status ON referral_payouts (status);
ALTER TABLE referral_rewards ADD COLUMN payout_id BIGINT;
CREATE INDEX ix_refrewards_payout ON referral_rewards (payout_id);
ALTER TABLE referral_settings ADD COLUMN referral_reward_destination VARCHAR(10) NOT NULL DEFAULT 'wallet';
ALTER TABLE referral_settings ADD COLUMN referral_withdraw_enabled BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE referral_settings ADD COLUMN referral_withdraw_min BIGINT NOT NULL DEFAULT 50000;
ALTER TABLE referral_settings ADD COLUMN referral_transfer_enabled BOOLEAN NOT NULL DEFAULT 1;
