RENAME TABLE panel_audit_logs TO audit_logs;

CREATE TABLE audit_logs (
    id INT NOT NULL AUTO_INCREMENT,
    actor_id BIGINT,
    actor_username VARCHAR(64),
    action VARCHAR(64) NOT NULL,
    target_type VARCHAR(40),
    target_id VARCHAR(64),
    detail TEXT,
    ip VARCHAR(64),
    created_at BIGINT NOT NULL,
    PRIMARY KEY (id)
);

ALTER TABLE audit_logs CHANGE COLUMN admin_id actor_id BIGINT NULL;
ALTER TABLE audit_logs CHANGE COLUMN admin_username actor_username VARCHAR(64) NULL;
DROP INDEX ix_panel_audit_created ON audit_logs;
DROP INDEX ix_panel_audit_admin ON audit_logs;
CREATE INDEX ix_audit_created ON audit_logs (created_at);
CREATE INDEX ix_audit_actor ON audit_logs (actor_id);
