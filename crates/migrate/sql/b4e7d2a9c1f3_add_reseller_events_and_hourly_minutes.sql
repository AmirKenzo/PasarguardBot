CREATE TABLE reseller_events (
    id INT NOT NULL AUTO_INCREMENT,
    reseller_type VARCHAR(20) NOT NULL DEFAULT 'panel',
    account_code BIGINT,
    telegram_id BIGINT,
    kind VARCHAR(32) NOT NULL,
    title VARCHAR(128) NOT NULL,
    actor_id BIGINT,
    actor_role VARCHAR(32),
    data TEXT,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_reseller_events_account ON reseller_events (account_code, created_at);
CREATE INDEX ix_reseller_events_user ON reseller_events (telegram_id, created_at);
CREATE INDEX ix_reseller_events_created ON reseller_events (created_at);
ALTER TABLE reseller_billing_snapshots ADD COLUMN billed_minutes INT;
CREATE INDEX ix_reseller_snapshots_account_time ON reseller_billing_snapshots (account_code, snapshot_at);
