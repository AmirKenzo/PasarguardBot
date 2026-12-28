CREATE TABLE `alembic_version` (
  `version_num` varchar(32) NOT NULL,
  PRIMARY KEY (`version_num`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `app_files` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `app_key` varchar(100) NOT NULL,
  `file_name` varchar(255) NOT NULL,
  `file_url` varchar(500) NOT NULL,
  `message_id` bigint(20) NOT NULL,
  `chat_id` bigint(20) NOT NULL,
  `topic_id` bigint(20) DEFAULT NULL,
  `tag_name` varchar(100) DEFAULT NULL,
  `file_size_mb` float DEFAULT NULL,
  `created_at` datetime NOT NULL,
  `updated_at` datetime NOT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_app_files_app_key` (`app_key`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `audit_logs` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `actor_id` bigint(20) DEFAULT NULL,
  `actor_username` varchar(64) DEFAULT NULL,
  `action` varchar(64) NOT NULL,
  `target_type` varchar(40) DEFAULT NULL,
  `target_id` varchar(64) DEFAULT NULL,
  `detail` text DEFAULT NULL,
  `ip` varchar(64) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_audit_created` (`created_at`),
  KEY `ix_audit_actor` (`actor_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `auto_cart` (
  `code` bigint(20) NOT NULL,
  `time` bigint(20) NOT NULL,
  `amount` bigint(20) NOT NULL,
  `first_amount` bigint(20) NOT NULL,
  `id` bigint(20) NOT NULL,
  `status` tinyint(1) DEFAULT NULL,
  `msg_id` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`code`),
  KEY `ix_auto_cart_status_time` (`status`,`time`),
  KEY `ix_auto_cart_amount_status` (`amount`,`status`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `bot_reseller_grants` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `reseller_id` int(11) NOT NULL,
  `service_id` int(11) NOT NULL,
  `status` varchar(20) NOT NULL DEFAULT 'pending',
  `price_per_gb` int(11) DEFAULT NULL,
  `max_users` int(11) DEFAULT NULL,
  `max_user_gb` float DEFAULT NULL,
  `max_user_days` int(11) DEFAULT NULL,
  `reject_reason` text DEFAULT NULL,
  `requested_at` bigint(20) NOT NULL,
  `decided_at` bigint(20) DEFAULT NULL,
  `decided_by` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_bot_reseller_grant` (`reseller_id`,`service_id`),
  KEY `ix_bot_reseller_grant_status` (`status`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `bot_reseller_services` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `panel_code` int(11) NOT NULL,
  `name` varchar(64) NOT NULL,
  `description` text DEFAULT NULL,
  `group_ids` text NOT NULL,
  `price_per_gb` int(11) NOT NULL DEFAULT 0,
  `sale_enabled` tinyint(1) NOT NULL DEFAULT 1,
  `max_users` int(11) NOT NULL DEFAULT 0,
  `max_user_gb` float NOT NULL DEFAULT 0,
  `max_user_days` int(11) NOT NULL DEFAULT 0,
  `created_at` bigint(20) NOT NULL,
  `updated_at` bigint(20) NOT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `bot_reseller_usage_hourly` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `reseller_id` int(11) NOT NULL,
  `service_id` int(11) NOT NULL,
  `hour` bigint(20) NOT NULL,
  `bytes` bigint(20) NOT NULL DEFAULT 0,
  `amount` float NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_bot_reseller_usage_hour` (`reseller_id`,`service_id`,`hour`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `bot_reseller_users` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `reseller_id` int(11) NOT NULL,
  `service_id` int(11) NOT NULL,
  `panel_code` int(11) NOT NULL,
  `panel_user_id` bigint(20) NOT NULL,
  `username` varchar(64) NOT NULL,
  `display_name` varchar(48) NOT NULL,
  `note` text DEFAULT NULL,
  `baseline_bytes` bigint(20) NOT NULL DEFAULT 0,
  `disabled_by` varchar(16) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  `deleted_at` bigint(20) DEFAULT NULL,
  `renew_alerted` varchar(64) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_bot_reseller_panel_user` (`panel_code`,`panel_user_id`),
  KEY `ix_bot_reseller_user_owner` (`reseller_id`,`deleted_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `bot_resellers` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `telegram_id` bigint(20) NOT NULL,
  `status` varchar(20) NOT NULL DEFAULT 'active',
  `username_prefix` varchar(16) NOT NULL,
  `username_suffix` varchar(16) NOT NULL DEFAULT '',
  `carry` float NOT NULL DEFAULT 0,
  `warned_hours` int(11) DEFAULT NULL,
  `frozen_at` bigint(20) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  `renew_alerts` tinyint(1) NOT NULL DEFAULT 1,
  `renew_checked_day` varchar(10) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_bot_reseller_tgid` (`telegram_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `bot_texts` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `key` varchar(100) NOT NULL,
  `value` text NOT NULL,
  `lang` varchar(10) NOT NULL DEFAULT 'fa',
  `banner_url` varchar(500) DEFAULT NULL,
  `banner_position` varchar(10) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_bot_texts_key_lang` (`key`,`lang`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `broadcast_jobs` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `created_by` bigint(20) NOT NULL,
  `status` varchar(20) NOT NULL,
  `target_mode` varchar(30) NOT NULL,
  `payload_json` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL CHECK (json_valid(`payload_json`)),
  `delay_ms` int(11) NOT NULL,
  `batch_size` int(11) NOT NULL,
  `batch_delay_ms` int(11) NOT NULL,
  `cursor_user_id` bigint(20) DEFAULT NULL,
  `total_targets` int(11) NOT NULL,
  `sent_ok` int(11) NOT NULL,
  `sent_fail` int(11) NOT NULL,
  `blocked` int(11) NOT NULL,
  `deleted` int(11) NOT NULL,
  `floodwait_count` int(11) NOT NULL,
  `created_at` bigint(20) NOT NULL,
  `started_at` bigint(20) DEFAULT NULL,
  `finished_at` bigint(20) DEFAULT NULL,
  `error_message` text DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_broadcast_jobs_created_by` (`created_by`),
  KEY `ix_broadcast_jobs_status` (`status`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `channels` (
  `id` bigint(20) NOT NULL,
  `link` varchar(100) NOT NULL,
  `title` varchar(100) NOT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_channels_id` (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `cryptopayments` (
  `order_id` bigint(20) NOT NULL AUTO_INCREMENT,
  `status` varchar(50) DEFAULT NULL,
  `user_id` bigint(20) NOT NULL,
  `arz` varchar(20) DEFAULT NULL,
  `amount` varchar(50) NOT NULL,
  `amount_irt` bigint(20) NOT NULL,
  `paytime` bigint(20) DEFAULT NULL,
  `createtime` bigint(20) NOT NULL,
  `msg_id` bigint(20) DEFAULT NULL,
  `tx_hash` varchar(128) DEFAULT NULL,
  PRIMARY KEY (`order_id`),
  UNIQUE KEY `uq_crypto_tx_hash` (`tx_hash`),
  KEY `ix_crypto_status_arz` (`status`,`arz`),
  KEY `ix_crypto_user` (`user_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `discount_code_uses` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `code_id` int(11) NOT NULL,
  `user_id` bigint(20) NOT NULL,
  `times_used` int(11) NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_discount_code_uses_code_user` (`code_id`,`user_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `discount_codes` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `code` varchar(100) NOT NULL,
  `discount_percentage` int(11) NOT NULL,
  `is_public` tinyint(1) DEFAULT NULL,
  `user_id` bigint(20) DEFAULT NULL,
  `expiration_date` bigint(20) DEFAULT NULL,
  `usage_limit` int(11) DEFAULT NULL,
  `times_used` int(11) DEFAULT NULL,
  `created_at` bigint(20) DEFAULT NULL,
  `per_user_limit` int(11) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `code` (`code`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `help_buttons` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `button_number` int(11) NOT NULL,
  `button_text` text DEFAULT NULL,
  `button_url` varchar(500) DEFAULT NULL,
  `button_style` varchar(20) DEFAULT NULL,
  `button_icon` bigint(20) DEFAULT NULL,
  `callback_key` varchar(80) DEFAULT NULL,
  `repo_owner` varchar(120) DEFAULT NULL,
  `repo_name` varchar(120) DEFAULT NULL,
  `categories` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin DEFAULT NULL CHECK (json_valid(`categories`)),
  `download_targets` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin DEFAULT NULL CHECK (json_valid(`download_targets`)),
  `default_file` varchar(255) DEFAULT NULL,
  `ios_url` varchar(500) DEFAULT NULL,
  `custom_message` text DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `button_number` (`button_number`),
  UNIQUE KEY `ix_help_buttons_callback_key` (`callback_key`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `ir_gateway_payments` (
  `id` bigint(20) NOT NULL,
  `gateway` varchar(20) NOT NULL,
  `order_id` varchar(24) NOT NULL,
  `authority` varchar(64) DEFAULT NULL,
  `user_id` bigint(20) NOT NULL,
  `sandbox` tinyint(1) NOT NULL DEFAULT 0,
  `source` varchar(10) NOT NULL DEFAULT 'bot',
  `amount` bigint(20) NOT NULL,
  `credited_amount` bigint(20) DEFAULT NULL,
  `status` varchar(20) NOT NULL DEFAULT 'pending',
  `ref_id` varchar(64) DEFAULT NULL,
  `card_pan` varchar(32) DEFAULT NULL,
  `message_id` bigint(20) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  `updated_at` bigint(20) DEFAULT NULL,
  `paid_at` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `ix_irgw_order_id` (`order_id`),
  KEY `ix_irgw_gateway_authority` (`gateway`,`authority`),
  KEY `ix_irgw_user_status` (`user_id`,`status`),
  KEY `ix_irgw_status` (`status`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `keyboard_buttons` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `button_key` varchar(100) NOT NULL,
  `button_text` text NOT NULL,
  `button_style` varchar(20) DEFAULT NULL,
  `button_icon` bigint(20) DEFAULT NULL,
  `description` text DEFAULT NULL,
  `sort_row` int(11) DEFAULT NULL,
  `sort_order` int(11) DEFAULT NULL,
  `hidden` tinyint(1) NOT NULL DEFAULT 0,
  `button_text_en` text DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `button_key` (`button_key`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `log_channels` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `log_type` varchar(50) NOT NULL,
  `destination_type` varchar(20) NOT NULL,
  `chat_id` bigint(20) NOT NULL,
  `topic_id` bigint(20) DEFAULT NULL,
  `is_active` tinyint(1) NOT NULL,
  `description` text DEFAULT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `manual_auto_approve_rules` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `min_successful_tx` int(11) NOT NULL DEFAULT 0,
  `max_successful_tx` int(11) DEFAULT NULL,
  `auto_approve_delay_minutes` int(11) NOT NULL DEFAULT 0,
  `is_active` tinyint(1) NOT NULL DEFAULT 1,
  `sort_order` int(11) NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `manual_cards` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `number` text NOT NULL,
  `name` text NOT NULL,
  `active` tinyint(1) DEFAULT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `panels` (
  `code` bigint(20) NOT NULL AUTO_INCREMENT,
  `name` varchar(50) NOT NULL,
  `enable` tinyint(1) DEFAULT NULL,
  `base_url` varchar(255) NOT NULL,
  `tunnel_url` varchar(255) DEFAULT NULL,
  `username` varchar(50) NOT NULL,
  `password` varchar(512) NOT NULL,
  `cookie` varchar(500) NOT NULL,
  `button_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL CHECK (json_valid(`button_settings`)),
  `subscription_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL CHECK (json_valid(`subscription_settings`)),
  `test_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL CHECK (json_valid(`test_settings`)),
  `renewal_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL CHECK (json_valid(`renewal_settings`)),
  `feature_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL CHECK (json_valid(`feature_settings`)),
  `auth_type` varchar(20) NOT NULL,
  `panel_type` varchar(20) NOT NULL DEFAULT 'pasarguard',
  PRIMARY KEY (`code`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `pending_configs` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `panel_code` bigint(20) NOT NULL,
  `panel_userid` bigint(20) NOT NULL,
  `username` varchar(64) NOT NULL,
  `telegram_id` bigint(20) NOT NULL,
  `approved` tinyint(1) NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`),
  UNIQUE KEY `ix_pending_configs_panel_user` (`panel_code`,`panel_userid`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `plans` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `price` float NOT NULL,
  `storage` float NOT NULL,
  `duration` int(11) NOT NULL,
  `panel_code` int(11) NOT NULL,
  `plan_type` varchar(20) NOT NULL,
  `data_limit_reset_strategy` varchar(20) NOT NULL,
  `ip_limit` int(11) NOT NULL,
  `display_button_text` text DEFAULT NULL,
  `button_style` varchar(20) DEFAULT NULL,
  `button_icon` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `receipt_hashes` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `phash` varchar(64) NOT NULL,
  `transaction_id` bigint(20) DEFAULT NULL,
  `user_id` bigint(20) NOT NULL,
  `created_at` bigint(20) NOT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `ix_receipt_hashes_phash` (`phash`),
  KEY `ix_receipt_tx` (`transaction_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `referral_payouts` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `user_id` bigint(20) NOT NULL,
  `amount` bigint(20) NOT NULL,
  `method` varchar(10) NOT NULL,
  `status` varchar(20) NOT NULL,
  `card_number` varchar(32) DEFAULT NULL,
  `card_holder` varchar(100) DEFAULT NULL,
  `admin_id` bigint(20) DEFAULT NULL,
  `admin_note` text DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  `reviewed_at` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_refpayouts_user` (`user_id`),
  KEY `ix_refpayouts_status` (`status`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `referral_rewards` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `referrer_id` bigint(20) NOT NULL,
  `referred_id` bigint(20) NOT NULL,
  `reward_amount` bigint(20) NOT NULL,
  `bonus_amount` bigint(20) NOT NULL,
  `transaction_id` bigint(20) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  `status` varchar(20) NOT NULL DEFAULT 'completed',
  `base_amount` bigint(20) DEFAULT NULL,
  `reward_percent` int(11) DEFAULT NULL,
  `bonus_percent` int(11) DEFAULT NULL,
  `payout_id` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `uq_refrewards_pair` (`referrer_id`,`referred_id`),
  KEY `ix_refrewards_referrer` (`referrer_id`),
  KEY `ix_refrewards_referred` (`referred_id`),
  KEY `ix_refrewards_payout` (`payout_id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `referral_settings` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `referral_enabled` tinyint(1) NOT NULL DEFAULT 1,
  `referral_reward_amount` bigint(20) NOT NULL DEFAULT 40000,
  `referral_bonus_amount` bigint(20) NOT NULL DEFAULT 40000,
  `referral_banner_text` text DEFAULT NULL,
  `referral_reward_mode` varchar(10) NOT NULL DEFAULT 'fixed',
  `referral_reward_percent` int(11) NOT NULL DEFAULT 10,
  `referral_reward_max` bigint(20) NOT NULL DEFAULT 0,
  `referral_bonus_mode` varchar(10) NOT NULL DEFAULT 'fixed',
  `referral_bonus_percent` int(11) NOT NULL DEFAULT 5,
  `referral_bonus_max` bigint(20) NOT NULL DEFAULT 0,
  `referral_reward_destination` varchar(10) NOT NULL DEFAULT 'wallet',
  `referral_withdraw_enabled` tinyint(1) NOT NULL DEFAULT 0,
  `referral_withdraw_min` bigint(20) NOT NULL DEFAULT 50000,
  `referral_transfer_enabled` tinyint(1) NOT NULL DEFAULT 1,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `reseller_accounts` (
  `code` bigint(20) NOT NULL AUTO_INCREMENT,
  `telegram_id` bigint(20) NOT NULL,
  `panel_code` int(11) NOT NULL,
  `panel_admin_id` bigint(20) DEFAULT NULL,
  `username` varchar(64) NOT NULL,
  `password_encrypted` varchar(512) NOT NULL,
  `plan_id` int(11) DEFAULT NULL,
  `pricing_mode` varchar(20) NOT NULL,
  `data_limit` bigint(20) DEFAULT NULL,
  `max_users` int(11) DEFAULT NULL,
  `purchased_volume` float DEFAULT NULL,
  `createtime` bigint(20) DEFAULT NULL,
  `expiration_time` bigint(20) DEFAULT NULL,
  `status` varchar(20) NOT NULL,
  `billing_state` text DEFAULT NULL,
  `usage_cap_bytes` bigint(20) DEFAULT NULL,
  `billed_traffic` bigint(20) DEFAULT NULL,
  `extra_users` int(11) DEFAULT NULL,
  PRIMARY KEY (`code`),
  KEY `ix_reseller_tgid` (`telegram_id`),
  KEY `ix_reseller_status_expiry` (`status`,`expiration_time`),
  KEY `ix_reseller_panel_username` (`panel_code`,`username`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `reseller_billing_snapshots` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `account_code` bigint(20) NOT NULL,
  `used_traffic` bigint(20) NOT NULL,
  `billed_amount` bigint(20) NOT NULL,
  `snapshot_at` bigint(20) NOT NULL,
  `billed_minutes` int(11) DEFAULT NULL,
  `used_bytes` bigint(20) DEFAULT NULL,
  `unit_price` float DEFAULT NULL,
  `period_start` bigint(20) DEFAULT NULL,
  `is_debt` tinyint(1) DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_reseller_billing_snapshots_account_code` (`account_code`),
  KEY `ix_reseller_snapshots_account_time` (`account_code`,`snapshot_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `reseller_events` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `reseller_type` varchar(20) NOT NULL DEFAULT 'panel',
  `account_code` bigint(20) DEFAULT NULL,
  `telegram_id` bigint(20) DEFAULT NULL,
  `kind` varchar(32) NOT NULL,
  `title` varchar(128) NOT NULL,
  `actor_id` bigint(20) DEFAULT NULL,
  `actor_role` varchar(32) DEFAULT NULL,
  `data` text DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_reseller_events_account` (`account_code`,`created_at`),
  KEY `ix_reseller_events_user` (`telegram_id`,`created_at`),
  KEY `ix_reseller_events_created` (`created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `reseller_plans` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `panel_code` int(11) NOT NULL,
  `pricing_mode` varchar(20) NOT NULL,
  `price` float NOT NULL,
  `unit_price` float NOT NULL,
  `min_volume` float NOT NULL,
  `max_volume` float NOT NULL,
  `volume_step` float NOT NULL,
  `data_limit` bigint(20) NOT NULL,
  `max_users` int(11) NOT NULL,
  `duration` int(11) NOT NULL,
  `role_id` int(11) NOT NULL,
  `role_name` varchar(64) DEFAULT NULL,
  `allowed_group_ids` text DEFAULT NULL,
  `permission_overrides` text DEFAULT NULL,
  `enable` tinyint(1) NOT NULL,
  `display_button_text` text DEFAULT NULL,
  `button_style` varchar(20) DEFAULT NULL,
  `button_icon` bigint(20) DEFAULT NULL,
  `addon_day_price` float NOT NULL DEFAULT 0,
  `addon_gb_price` float NOT NULL DEFAULT 0,
  `addon_user_price` float NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `secrets` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `name` varchar(64) NOT NULL,
  `value` text NOT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `name` (`name`)
) ENGINE=InnoDB AUTO_INCREMENT=3 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `services` (
  `code` bigint(20) NOT NULL AUTO_INCREMENT,
  `username` varchar(64) NOT NULL,
  `enable` tinyint(1) NOT NULL,
  `in_panel` bigint(20) DEFAULT NULL,
  `panel_userid` bigint(20) DEFAULT NULL,
  `id` bigint(20) DEFAULT NULL,
  `package_size` bigint(20) DEFAULT NULL,
  `createtime` bigint(20) DEFAULT NULL,
  `expiration_time` bigint(20) DEFAULT NULL,
  `warning` int(11) NOT NULL,
  `warning_time` bigint(20) DEFAULT NULL,
  `low_volume_notified` tinyint(1) NOT NULL,
  `expire_notified` tinyint(1) NOT NULL,
  `data_limit_reset_strategy` varchar(20) NOT NULL,
  `ip_limit` int(11) NOT NULL,
  `is_test` tinyint(1) DEFAULT NULL,
  `period_start` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`code`),
  KEY `ix_services_id` (`id`),
  KEY `ix_services_panel_expiry` (`in_panel`,`expiration_time`),
  KEY `ix_services_panel_username` (`in_panel`,`username`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `settings` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `core_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL DEFAULT json_object() CHECK (json_valid(`core_settings`)),
  `payment_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL DEFAULT json_object() CHECK (json_valid(`payment_settings`)),
  `purchase_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL DEFAULT json_object() CHECK (json_valid(`purchase_settings`)),
  `service_tools_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL DEFAULT json_object() CHECK (json_valid(`service_tools_settings`)),
  `reseller_settings` longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL DEFAULT json_object() CHECK (json_valid(`reseller_settings`)),
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `stars_transactions` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `invoice_no` varchar(16) NOT NULL,
  `user_id` bigint(20) NOT NULL,
  `amount` bigint(20) NOT NULL,
  `stars` bigint(20) NOT NULL,
  `status` varchar(20) NOT NULL DEFAULT 'pending',
  `created_at` bigint(20) NOT NULL,
  `paid_at` bigint(20) DEFAULT NULL,
  `message_id` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `ix_stars_invoice_no` (`invoice_no`),
  KEY `ix_stars_user_status` (`user_id`,`status`),
  KEY `ix_stars_status_created` (`status`,`created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `theme_pack_imports` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `pack_id` int(11) DEFAULT NULL,
  `actor_id` bigint(20) DEFAULT NULL,
  `pack_name` varchar(100) DEFAULT NULL,
  `mode` varchar(10) NOT NULL DEFAULT 'merge',
  `summary` text DEFAULT NULL,
  `backup` longtext NOT NULL,
  `created_at` bigint(20) NOT NULL,
  `restored_at` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_theme_pack_imports_created` (`created_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `theme_packs` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `name` varchar(100) NOT NULL,
  `data` longtext NOT NULL,
  `source_bot` varchar(40) DEFAULT NULL,
  `created_by` bigint(20) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  `updated_at` bigint(20) NOT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `tonpays_invoices` (
  `id` bigint(20) NOT NULL,
  `order_id` varchar(20) NOT NULL,
  `invoice_id` varchar(64) DEFAULT NULL,
  `user_id` bigint(20) NOT NULL,
  `mode` varchar(10) NOT NULL DEFAULT 'standard',
  `source` varchar(10) NOT NULL DEFAULT 'bot',
  `amount` bigint(20) NOT NULL,
  `final_amount` bigint(20) DEFAULT NULL,
  `credited_amount` bigint(20) DEFAULT NULL,
  `status` varchar(20) NOT NULL DEFAULT 'pending',
  `invoice_url` text DEFAULT NULL,
  `web_invoice_url` text DEFAULT NULL,
  `card_number` varchar(64) DEFAULT NULL,
  `card_name` varchar(128) DEFAULT NULL,
  `receipt_sent` tinyint(1) NOT NULL DEFAULT 0,
  `message_id` bigint(20) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  `updated_at` bigint(20) DEFAULT NULL,
  `paid_at` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `ix_tonpays_order_id` (`order_id`),
  KEY `ix_tonpays_invoice_id` (`invoice_id`),
  KEY `ix_tonpays_user_status` (`user_id`,`status`),
  KEY `ix_tonpays_status` (`status`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `transactions` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `user_id` bigint(20) NOT NULL,
  `amount` bigint(20) NOT NULL,
  `method` varchar(20) NOT NULL,
  `status` varchar(20) NOT NULL,
  `created_at` bigint(20) NOT NULL,
  `completed_at` bigint(20) DEFAULT NULL,
  `message_id` bigint(20) DEFAULT NULL,
  `message_chat_id` bigint(20) DEFAULT NULL,
  `auto_approve_at` bigint(20) DEFAULT NULL,
  `auto_approve_rule_id` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_tx_auto_approve_at` (`auto_approve_at`),
  KEY `ix_tx_status_created` (`status`,`created_at`),
  KEY `ix_tx_user_method_status` (`user_id`,`method`,`status`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `trial_records` (
  `service_code` bigint(20) NOT NULL,
  `user_id` bigint(20) NOT NULL,
  `panel_code` bigint(20) DEFAULT NULL,
  `data_limit` bigint(20) DEFAULT NULL,
  `started_at` bigint(20) NOT NULL,
  `ended_at` bigint(20) DEFAULT NULL,
  `ended_by` varchar(8) DEFAULT NULL,
  `used_bytes` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`service_code`),
  KEY `ix_trial_records_user_id` (`user_id`),
  KEY `ix_trial_records_started_at` (`started_at`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `user` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `status` varchar(50) DEFAULT NULL,
  `time_s` bigint(20) DEFAULT NULL,
  `ref` bigint(20) DEFAULT NULL,
  `number` varchar(20) DEFAULT NULL,
  `amount` bigint(20) DEFAULT NULL,
  `invite` int(11) DEFAULT NULL,
  `tested` tinyint(1) DEFAULT NULL,
  `page` int(11) DEFAULT NULL,
  `language` varchar(5) NOT NULL DEFAULT 'fa',
  `last_dice_roll` bigint(20) DEFAULT NULL,
  `current_game_data` varchar(100) DEFAULT NULL,
  `show_volume` tinyint(1) NOT NULL DEFAULT 1,
  `show_panel` tinyint(1) NOT NULL DEFAULT 1,
  `show_service_word` tinyint(1) NOT NULL DEFAULT 1,
  `show_config_name` tinyint(1) NOT NULL DEFAULT 0,
  `service_buttons_per_row` int(11) NOT NULL DEFAULT 1,
  `service_button_rows` int(11) NOT NULL DEFAULT 5,
  `safe_mode` tinyint(1) DEFAULT NULL,
  `session_version` int(11) NOT NULL DEFAULT 0,
  `api_key_hash` varchar(64) DEFAULT NULL,
  `api_key_encrypted` text DEFAULT NULL,
  `api_key_created_at` bigint(20) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `api_key_hash` (`api_key_hash`),
  KEY `ix_user_number` (`number`),
  KEY `ix_user_ref` (`ref`),
  KEY `ix_user_status` (`status`),
  KEY `ix_user_time_s` (`time_s`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `wallet_ledger` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `user_id` bigint(20) NOT NULL,
  `delta` bigint(20) NOT NULL,
  `balance_after` bigint(20) DEFAULT NULL,
  `reason` varchar(32) NOT NULL,
  `ref_type` varchar(32) DEFAULT NULL,
  `ref_id` varchar(64) DEFAULT NULL,
  `actor_id` bigint(20) DEFAULT NULL,
  `note` varchar(255) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  PRIMARY KEY (`id`),
  KEY `ix_wallet_ledger_user_id_id` (`user_id`,`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `wallets` (
  `id` bigint(20) NOT NULL AUTO_INCREMENT,
  `address` text NOT NULL,
  `type` text NOT NULL,
  `api_key` text DEFAULT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

CREATE TABLE `webapp_themes` (
  `id` int(11) NOT NULL AUTO_INCREMENT,
  `name` varchar(100) NOT NULL,
  `data` text NOT NULL,
  `source_bot` varchar(40) DEFAULT NULL,
  `imported` tinyint(1) NOT NULL DEFAULT 0,
  `created_by` bigint(20) DEFAULT NULL,
  `created_at` bigint(20) NOT NULL,
  `updated_at` bigint(20) NOT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
