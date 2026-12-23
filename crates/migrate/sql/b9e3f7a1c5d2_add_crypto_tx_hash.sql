ALTER TABLE cryptopayments ADD COLUMN tx_hash VARCHAR(128);
CREATE UNIQUE INDEX uq_crypto_tx_hash ON cryptopayments (tx_hash);
