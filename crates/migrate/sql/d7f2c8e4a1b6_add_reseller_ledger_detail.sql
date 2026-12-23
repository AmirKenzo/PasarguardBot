ALTER TABLE reseller_billing_snapshots ADD COLUMN used_bytes BIGINT;
ALTER TABLE reseller_billing_snapshots ADD COLUMN unit_price FLOAT;
ALTER TABLE reseller_billing_snapshots ADD COLUMN period_start BIGINT;
ALTER TABLE reseller_billing_snapshots ADD COLUMN is_debt BOOLEAN;
