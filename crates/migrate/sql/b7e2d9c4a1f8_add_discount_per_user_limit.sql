ALTER TABLE discount_codes ADD COLUMN per_user_limit INTEGER;

CREATE TABLE discount_code_uses (
    id BIGINT NOT NULL AUTO_INCREMENT,
    code_id INTEGER NOT NULL,
    user_id BIGINT NOT NULL,
    times_used INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX uq_discount_code_uses_code_user ON discount_code_uses (code_id, user_id);
