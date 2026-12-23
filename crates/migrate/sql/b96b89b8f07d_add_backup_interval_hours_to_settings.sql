ALTER TABLE settings ADD COLUMN backup_interval_hours INT NOT NULL DEFAULT 24;
ALTER TABLE settings DROP COLUMN reseller_usage_billing_enabled;
