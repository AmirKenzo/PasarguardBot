CREATE TABLE reseller_accounts (
    code BIGINT NOT NULL AUTO_INCREMENT,
    telegram_id BIGINT NOT NULL,
    panel_code INT NOT NULL,
    panel_admin_id BIGINT,
    username VARCHAR(64) NOT NULL,
    password_encrypted VARCHAR(512) NOT NULL,
    plan_id INT,
    pricing_mode VARCHAR(20) NOT NULL,
    data_limit BIGINT,
    max_users INT,
    purchased_volume FLOAT,
    createtime BIGINT,
    expiration_time BIGINT,
    status VARCHAR(20) NOT NULL,
    billing_state TEXT,
    PRIMARY KEY (code)
);

CREATE TABLE reseller_billing_snapshots (
    id INT NOT NULL AUTO_INCREMENT,
    account_code BIGINT NOT NULL,
    used_traffic BIGINT NOT NULL,
    billed_amount BIGINT NOT NULL,
    snapshot_at BIGINT NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_reseller_billing_snapshots_account_code ON reseller_billing_snapshots (account_code);

CREATE TABLE reseller_plans (
    id INT NOT NULL AUTO_INCREMENT,
    panel_code INT NOT NULL,
    pricing_mode VARCHAR(20) NOT NULL,
    price FLOAT NOT NULL,
    unit_price FLOAT NOT NULL,
    min_volume FLOAT NOT NULL,
    max_volume FLOAT NOT NULL,
    volume_step FLOAT NOT NULL,
    data_limit BIGINT NOT NULL,
    max_users INT NOT NULL,
    duration INT NOT NULL,
    role_id INT NOT NULL,
    role_name VARCHAR(64),
    allowed_group_ids TEXT,
    permission_overrides TEXT,
    enable BOOLEAN NOT NULL,
    display_button_text TEXT,
    button_style VARCHAR(20),
    button_icon BIGINT,
    PRIMARY KEY (id)
);

ALTER TABLE settings ADD COLUMN reseller_sale_mode BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE settings ADD COLUMN reseller_usage_billing_enabled BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE settings ADD COLUMN reseller_min_wallet_balance BIGINT NOT NULL DEFAULT 100000;
