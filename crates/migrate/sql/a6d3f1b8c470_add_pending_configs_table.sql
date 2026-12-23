CREATE TABLE pending_configs (
    id BIGINT NOT NULL AUTO_INCREMENT,
    panel_code BIGINT NOT NULL,
    panel_userid BIGINT NOT NULL,
    username VARCHAR(64) NOT NULL,
    telegram_id BIGINT NOT NULL,
    approved BOOLEAN NOT NULL DEFAULT 0,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_pending_configs_panel_user ON pending_configs (panel_code, panel_userid);
