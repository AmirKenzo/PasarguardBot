ALTER TABLE reseller_plans ADD COLUMN addon_day_price FLOAT NOT NULL DEFAULT 0;
ALTER TABLE reseller_plans ADD COLUMN addon_gb_price FLOAT NOT NULL DEFAULT 0;
ALTER TABLE reseller_plans ADD COLUMN addon_user_price FLOAT NOT NULL DEFAULT 0;
ALTER TABLE reseller_accounts ADD COLUMN extra_users INT;

UPDATE reseller_accounts AS a JOIN reseller_plans AS p ON p.id = a.plan_id
SET a.extra_users = a.max_users - p.max_users
WHERE p.max_users > 0 AND a.max_users > p.max_users;
