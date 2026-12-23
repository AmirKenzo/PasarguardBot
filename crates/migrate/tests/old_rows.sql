INSERT INTO settings (id) VALUES (1);
INSERT INTO settings (id, bot_mode, backup_interval_hours, manual_card_visibility, arz_usd, manual_deposit_max)
VALUES (2, 0, 6, 'all', NULL, 9000000000);
INSERT INTO keyboard_buttons (id, button_key, button_text, button_style) VALUES
    (1, 'bt.menu_buy', ' 「 Buy 」 ', NULL),
    (2, 'bt.menu_glass', '「Glass」', 'glass'),
    (3, 'bt.menu_plain', 'Plain', 'primary'),
    (4, 'bt.other', '「Other」', NULL);
INSERT INTO bot_texts (id, `key`, value, lang) VALUES (1, 'a', 'x', NULL), (2, 'b', 'x', ''), (3, 'c', 'x', 'en');
INSERT INTO panels (code, name, base_url, username, password, cookie, auth_type, button_settings,
    subscription_settings, test_settings, renewal_settings, feature_settings) VALUES
    (1, 'p', 'u', 'u', 'p', '', '', '{}', '{}', '{}', '{}',
        '{"reseller_user_capacity": {"enabled": true, "price_per_user": "3500"}}'),
    (2, 'p', 'u', 'u', 'p', '', '', '{}', '{}', '{}', '{}', '{"reseller_user_capacity": {"enabled": 1}}'),
    (3, 'p', 'u', 'u', 'p', '', '', '{}', '{}', '{}', '{}', '[]');
INSERT INTO reseller_plans (id, panel_code, pricing_mode, price, unit_price, min_volume, max_volume, volume_step,
    data_limit, max_users, duration, role_id, enable) VALUES
    (1, 1, 'fixed', 1, 1, 1, 1, 1, 0, 10, 30, 1, 1),
    (2, 2, 'fixed', 1, 1, 1, 1, 1, 0, 0, 30, 1, 1),
    (3, 3, 'fixed', 1, 1, 1, 1, 1, 0, 10, 30, 1, 1);
INSERT INTO reseller_accounts (code, telegram_id, panel_code, username, password_encrypted, plan_id, pricing_mode,
    max_users, status, billing_state) VALUES
    (1, 1, 1, 'a', 'x', 1, 'usage', 15, 'active', '{"last_used_traffic": 1}'),
    (2, 1, 2, 'b', 'x', 2, 'usage', 15, 'active', '{"last_used_traffic": 77.9}'),
    (3, 1, 3, 'c', 'x', 3, 'usage', NULL, 'active', '{"last_used_traffic": "broken"}'),
    (4, 1, 3, 'd', 'x', NULL, 'usage', 15, 'active', 'not json'),
    (5, 1, 3, 'e', 'x', 3, 'fixed', 5, 'active', '{"last_used_traffic": 5}');
INSERT INTO reseller_billing_snapshots (id, account_code, used_traffic, billed_amount, snapshot_at) VALUES
    (1, 1, 1000, 1, 10), (2, 1, 800, 1, 20), (3, 1, 900, 1, 20);
INSERT INTO wallets (id, address, type) VALUES
    (1, 'a', 'USDT'), (2, 'a', ' usdt '), (3, 'a', 'USDT-TON'), (4, 'a', 'USDT-BEP20'), (5, 'a', 'TRX');
INSERT INTO cryptopayments (order_id, status, user_id, arz, amount, amount_irt, createtime) VALUES
    (1, 'pending', 1, 'USDT', '1', 1, 1), (2, 'paid', 1, 'usdt', '1', 1, 1),
    (3, 'pending', 1, 'USDT-TON', '1', 1, 1), (4, 'expired', 1, NULL, '1', 1, 1);
