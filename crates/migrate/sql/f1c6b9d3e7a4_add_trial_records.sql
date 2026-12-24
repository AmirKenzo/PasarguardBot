CREATE TABLE trial_records (
    service_code BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    panel_code BIGINT,
    data_limit BIGINT,
    started_at BIGINT NOT NULL,
    ended_at BIGINT,
    ended_by VARCHAR(8),
    used_bytes BIGINT,
    PRIMARY KEY (service_code)
);

CREATE INDEX ix_trial_records_user_id ON trial_records (user_id);

CREATE INDEX ix_trial_records_started_at ON trial_records (started_at);
