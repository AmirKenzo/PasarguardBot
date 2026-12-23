CREATE TABLE tonpays_invoices (
    id BIGINT NOT NULL,
    order_id VARCHAR(20) NOT NULL,
    invoice_id VARCHAR(64),
    user_id BIGINT NOT NULL,
    mode VARCHAR(10) NOT NULL DEFAULT 'standard',
    source VARCHAR(10) NOT NULL DEFAULT 'bot',
    amount BIGINT NOT NULL,
    final_amount BIGINT,
    credited_amount BIGINT,
    status VARCHAR(20) NOT NULL DEFAULT 'pending',
    invoice_url TEXT,
    web_invoice_url TEXT,
    card_number VARCHAR(64),
    card_name VARCHAR(128),
    receipt_sent BOOLEAN NOT NULL DEFAULT 0,
    message_id BIGINT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT,
    paid_at BIGINT,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_tonpays_order_id ON tonpays_invoices (order_id);
CREATE INDEX ix_tonpays_invoice_id ON tonpays_invoices (invoice_id);
CREATE INDEX ix_tonpays_user_status ON tonpays_invoices (user_id, status);
CREATE INDEX ix_tonpays_status ON tonpays_invoices (status);
