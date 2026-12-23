CREATE TABLE auto_cart (
    code BIGINT NOT NULL,
    time BIGINT NOT NULL,
    amount BIGINT NOT NULL,
    first_amount BIGINT NOT NULL,
    id BIGINT NOT NULL,
    status BOOLEAN,
    msg_id BIGINT,
    PRIMARY KEY (code)
);

CREATE INDEX ix_auto_cart_status_time ON auto_cart (status, time);
CREATE INDEX ix_auto_cart_amount_status ON auto_cart (amount, status);
