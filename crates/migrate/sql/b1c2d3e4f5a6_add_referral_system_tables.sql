CREATE TABLE referral_rewards (
    id BIGINT NOT NULL AUTO_INCREMENT,
    referrer_id BIGINT NOT NULL,
    referred_id BIGINT NOT NULL,
    reward_amount BIGINT NOT NULL,
    bonus_amount BIGINT NOT NULL,
    transaction_id BIGINT,
    created_at BIGINT NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'completed',
    PRIMARY KEY (id)
);

CREATE INDEX ix_refrewards_referrer ON referral_rewards (referrer_id);
CREATE INDEX ix_refrewards_referred ON referral_rewards (referred_id);

CREATE TABLE referral_settings (
    id BIGINT NOT NULL AUTO_INCREMENT,
    referral_enabled BOOLEAN NOT NULL DEFAULT 1,
    referral_reward_amount BIGINT NOT NULL DEFAULT 40000,
    referral_bonus_amount BIGINT NOT NULL DEFAULT 40000,
    referral_banner_text TEXT,
    PRIMARY KEY (id)
);
