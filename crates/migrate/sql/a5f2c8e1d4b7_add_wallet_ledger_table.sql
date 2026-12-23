CREATE TABLE wallet_ledger (
    id INT NOT NULL AUTO_INCREMENT,
    user_id BIGINT NOT NULL,
    delta BIGINT NOT NULL,
    balance_after BIGINT,
    reason VARCHAR(32) NOT NULL,
    ref_type VARCHAR(32),
    ref_id VARCHAR(64),
    actor_id BIGINT,
    note VARCHAR(255),
    created_at BIGINT NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_wallet_ledger_user_id_id ON wallet_ledger (user_id, id);
