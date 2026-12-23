CREATE TABLE panel_audit_logs (
    id INT NOT NULL AUTO_INCREMENT,
    admin_id BIGINT,
    admin_username VARCHAR(64),
    action VARCHAR(64) NOT NULL,
    target_type VARCHAR(40),
    target_id VARCHAR(64),
    detail TEXT,
    ip VARCHAR(64),
    created_at BIGINT NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_panel_audit_created ON panel_audit_logs (created_at);
CREATE INDEX ix_panel_audit_admin ON panel_audit_logs (admin_id);
ALTER TABLE keyboard_buttons ADD COLUMN sort_row INT;
ALTER TABLE keyboard_buttons ADD COLUMN sort_order INT;
ALTER TABLE keyboard_buttons ADD COLUMN hidden BOOLEAN NOT NULL DEFAULT 0;
