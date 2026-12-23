CREATE TABLE ir_gateway_payments (
    id BIGINT NOT NULL,
    gateway VARCHAR(20) NOT NULL,
    order_id VARCHAR(24) NOT NULL,
    authority VARCHAR(64),
    user_id BIGINT NOT NULL,
    sandbox BOOLEAN NOT NULL DEFAULT 0,
    source VARCHAR(10) NOT NULL DEFAULT 'bot',
    amount BIGINT NOT NULL,
    credited_amount BIGINT,
    status VARCHAR(20) NOT NULL DEFAULT 'pending',
    ref_id VARCHAR(64),
    card_pan VARCHAR(32),
    message_id BIGINT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT,
    paid_at BIGINT,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_irgw_order_id ON ir_gateway_payments (order_id);
CREATE INDEX ix_irgw_gateway_authority ON ir_gateway_payments (gateway, authority);
CREATE INDEX ix_irgw_user_status ON ir_gateway_payments (user_id, status);
CREATE INDEX ix_irgw_status ON ir_gateway_payments (status);
