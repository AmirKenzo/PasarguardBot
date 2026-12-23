ALTER TABLE referral_settings ADD COLUMN referral_reward_mode VARCHAR(10) NOT NULL DEFAULT 'fixed';
ALTER TABLE referral_settings ADD COLUMN referral_reward_percent INT NOT NULL DEFAULT 10;
ALTER TABLE referral_settings ADD COLUMN referral_reward_max BIGINT NOT NULL DEFAULT 0;
ALTER TABLE referral_settings ADD COLUMN referral_bonus_mode VARCHAR(10) NOT NULL DEFAULT 'fixed';
ALTER TABLE referral_settings ADD COLUMN referral_bonus_percent INT NOT NULL DEFAULT 5;
ALTER TABLE referral_settings ADD COLUMN referral_bonus_max BIGINT NOT NULL DEFAULT 0;
ALTER TABLE referral_rewards ADD COLUMN base_amount BIGINT;
ALTER TABLE referral_rewards ADD COLUMN reward_percent INT;
ALTER TABLE referral_rewards ADD COLUMN bonus_percent INT;
