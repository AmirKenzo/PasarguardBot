ALTER TABLE `user` ADD COLUMN session_version INT NOT NULL DEFAULT 0;
ALTER TABLE `user` ADD COLUMN api_key_hash VARCHAR(64);
ALTER TABLE `user` ADD COLUMN api_key_encrypted TEXT;
ALTER TABLE `user` ADD COLUMN api_key_created_at BIGINT;
CREATE UNIQUE INDEX api_key_hash ON `user` (api_key_hash);
