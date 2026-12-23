ALTER TABLE bot_resellers ADD COLUMN renew_alerts BOOLEAN NOT NULL DEFAULT 1;
ALTER TABLE bot_resellers ADD COLUMN renew_checked_day VARCHAR(10);
ALTER TABLE bot_reseller_users ADD COLUMN renew_alerted VARCHAR(64);
