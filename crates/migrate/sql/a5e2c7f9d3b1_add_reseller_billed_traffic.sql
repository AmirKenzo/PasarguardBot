ALTER TABLE reseller_accounts ADD COLUMN billed_traffic BIGINT;

UPDATE reseller_accounts AS a SET billed_traffic = (
    SELECT s.used_traffic FROM reseller_billing_snapshots AS s
    WHERE s.account_code = a.code AND s.billed_minutes IS NULL
    ORDER BY s.snapshot_at DESC, s.id DESC LIMIT 1
) WHERE a.pricing_mode = 'usage';
