CREATE TABLE bot_reseller_services (
    id INT NOT NULL AUTO_INCREMENT,
    panel_code INT NOT NULL,
    name VARCHAR(64) NOT NULL,
    description TEXT,
    group_ids TEXT NOT NULL,
    price_per_gb INT NOT NULL DEFAULT 0,
    sale_enabled BOOLEAN NOT NULL DEFAULT 1,
    max_users INT NOT NULL DEFAULT 0,
    max_user_gb FLOAT NOT NULL DEFAULT 0,
    max_user_days INT NOT NULL DEFAULT 0,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (id)
);

CREATE TABLE bot_resellers (
    id INT NOT NULL AUTO_INCREMENT,
    telegram_id BIGINT NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'active',
    username_prefix VARCHAR(16) NOT NULL,
    username_suffix VARCHAR(16) NOT NULL DEFAULT '',
    carry FLOAT NOT NULL DEFAULT 0,
    warned_hours INT,
    frozen_at BIGINT,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (id),
    CONSTRAINT uq_bot_reseller_tgid UNIQUE (telegram_id)
);

CREATE TABLE bot_reseller_grants (
    id INT NOT NULL AUTO_INCREMENT,
    reseller_id INT NOT NULL,
    service_id INT NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'pending',
    price_per_gb INT,
    max_users INT,
    max_user_gb FLOAT,
    max_user_days INT,
    reject_reason TEXT,
    requested_at BIGINT NOT NULL,
    decided_at BIGINT,
    decided_by BIGINT,
    PRIMARY KEY (id),
    CONSTRAINT uq_bot_reseller_grant UNIQUE (reseller_id, service_id)
);

CREATE INDEX ix_bot_reseller_grant_status ON bot_reseller_grants (status);

CREATE TABLE bot_reseller_users (
    id INT NOT NULL AUTO_INCREMENT,
    reseller_id INT NOT NULL,
    service_id INT NOT NULL,
    panel_code INT NOT NULL,
    panel_user_id BIGINT NOT NULL,
    username VARCHAR(64) NOT NULL,
    display_name VARCHAR(48) NOT NULL,
    note TEXT,
    baseline_bytes BIGINT NOT NULL DEFAULT 0,
    disabled_by VARCHAR(16),
    created_at BIGINT NOT NULL,
    deleted_at BIGINT,
    PRIMARY KEY (id),
    CONSTRAINT uq_bot_reseller_panel_user UNIQUE (panel_code, panel_user_id)
);

CREATE INDEX ix_bot_reseller_user_owner ON bot_reseller_users (reseller_id, deleted_at);

CREATE TABLE bot_reseller_usage_hourly (
    id INT NOT NULL AUTO_INCREMENT,
    reseller_id INT NOT NULL,
    service_id INT NOT NULL,
    hour BIGINT NOT NULL,
    bytes BIGINT NOT NULL DEFAULT 0,
    amount FLOAT NOT NULL DEFAULT 0,
    PRIMARY KEY (id),
    CONSTRAINT uq_bot_reseller_usage_hour UNIQUE (reseller_id, service_id, hour)
);
