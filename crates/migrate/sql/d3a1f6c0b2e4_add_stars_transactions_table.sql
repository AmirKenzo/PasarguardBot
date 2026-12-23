CREATE TABLE stars_transactions (
    id BIGINT NOT NULL AUTO_INCREMENT,
    invoice_no VARCHAR(16) NOT NULL,
    user_id BIGINT NOT NULL,
    amount BIGINT NOT NULL,
    stars BIGINT NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'pending',
    created_at BIGINT NOT NULL,
    paid_at BIGINT,
    message_id BIGINT,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_stars_invoice_no ON stars_transactions (invoice_no);
CREATE INDEX ix_stars_user_status ON stars_transactions (user_id, status);
