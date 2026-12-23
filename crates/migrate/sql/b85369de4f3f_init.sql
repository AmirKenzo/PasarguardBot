CREATE TABLE app_files (
    id BIGINT NOT NULL AUTO_INCREMENT,
    app_key VARCHAR(100) NOT NULL,
    file_name VARCHAR(255) NOT NULL,
    file_url VARCHAR(500) NOT NULL,
    message_id BIGINT NOT NULL,
    chat_id BIGINT NOT NULL,
    topic_id BIGINT,
    tag_name VARCHAR(100),
    file_size_mb FLOAT,
    created_at DATETIME NOT NULL,
    updated_at DATETIME NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_app_files_app_key ON app_files (app_key);

CREATE TABLE bot_texts (
    id BIGINT NOT NULL AUTO_INCREMENT,
    `key` VARCHAR(100) NOT NULL,
    value TEXT NOT NULL,
    lang VARCHAR(10),
    banner_url VARCHAR(500),
    banner_position VARCHAR(10),
    PRIMARY KEY (id),
    UNIQUE (`key`)
);

CREATE TABLE broadcast_jobs (
    id INT NOT NULL AUTO_INCREMENT,
    created_by BIGINT NOT NULL,
    status VARCHAR(20) NOT NULL,
    target_mode VARCHAR(30) NOT NULL,
    payload_json JSON NOT NULL,
    delay_ms INT NOT NULL,
    batch_size INT NOT NULL,
    batch_delay_ms INT NOT NULL,
    cursor_user_id BIGINT,
    total_targets INT NOT NULL,
    sent_ok INT NOT NULL,
    sent_fail INT NOT NULL,
    blocked INT NOT NULL,
    deleted INT NOT NULL,
    floodwait_count INT NOT NULL,
    created_at BIGINT NOT NULL,
    started_at BIGINT,
    finished_at BIGINT,
    error_message TEXT,
    PRIMARY KEY (id)
);

CREATE INDEX ix_broadcast_jobs_created_by ON broadcast_jobs (created_by);
CREATE INDEX ix_broadcast_jobs_status ON broadcast_jobs (status);

CREATE TABLE channels (
    id BIGINT NOT NULL,
    link VARCHAR(100) NOT NULL,
    title VARCHAR(100) NOT NULL,
    PRIMARY KEY (id)
);

CREATE INDEX ix_channels_id ON channels (id);

CREATE TABLE cryptopayments (
    order_id BIGINT NOT NULL AUTO_INCREMENT,
    status VARCHAR(50),
    user_id BIGINT NOT NULL,
    arz VARCHAR(20),
    amount VARCHAR(50) NOT NULL,
    amount_irt BIGINT NOT NULL,
    paytime BIGINT,
    createtime BIGINT NOT NULL,
    msg_id BIGINT,
    PRIMARY KEY (order_id)
);

CREATE TABLE discount_codes (
    id INT NOT NULL AUTO_INCREMENT,
    code VARCHAR(100) NOT NULL,
    discount_percentage INT NOT NULL,
    is_public BOOLEAN,
    user_id BIGINT,
    expiration_date BIGINT,
    usage_limit INT,
    times_used INT,
    created_at BIGINT,
    PRIMARY KEY (id),
    UNIQUE (code)
);

CREATE TABLE help_buttons (
    id BIGINT NOT NULL AUTO_INCREMENT,
    button_number INT NOT NULL,
    button_text TEXT,
    button_url VARCHAR(500),
    button_style VARCHAR(20),
    button_icon BIGINT,
    callback_key VARCHAR(80),
    repo_owner VARCHAR(120),
    repo_name VARCHAR(120),
    categories JSON,
    download_targets JSON,
    default_file VARCHAR(255),
    ios_url VARCHAR(500),
    custom_message TEXT,
    PRIMARY KEY (id),
    UNIQUE (button_number)
);

CREATE UNIQUE INDEX ix_help_buttons_callback_key ON help_buttons (callback_key);

CREATE TABLE keyboard_buttons (
    id BIGINT NOT NULL AUTO_INCREMENT,
    button_key VARCHAR(100) NOT NULL,
    button_text TEXT NOT NULL,
    button_style VARCHAR(20),
    button_icon BIGINT,
    description TEXT,
    PRIMARY KEY (id),
    UNIQUE (button_key)
);

CREATE TABLE log_channels (
    id BIGINT NOT NULL AUTO_INCREMENT,
    log_type VARCHAR(50) NOT NULL,
    destination_type VARCHAR(20) NOT NULL,
    chat_id BIGINT NOT NULL,
    topic_id BIGINT,
    is_active BOOLEAN NOT NULL,
    description TEXT,
    PRIMARY KEY (id)
);

CREATE TABLE manual_auto_approve_rules (
    id BIGINT NOT NULL AUTO_INCREMENT,
    min_successful_tx INT NOT NULL DEFAULT 0,
    max_successful_tx INT,
    auto_approve_delay_minutes INT NOT NULL DEFAULT 0,
    is_active BOOLEAN NOT NULL DEFAULT 1,
    sort_order INT NOT NULL DEFAULT 0,
    PRIMARY KEY (id)
);

CREATE TABLE manual_cards (
    id BIGINT NOT NULL AUTO_INCREMENT,
    number TEXT NOT NULL,
    name TEXT NOT NULL,
    active BOOLEAN,
    PRIMARY KEY (id)
);

CREATE TABLE panels (
    code BIGINT NOT NULL AUTO_INCREMENT,
    name VARCHAR(50) NOT NULL,
    enable BOOLEAN,
    base_url VARCHAR(255) NOT NULL,
    tunnel_url VARCHAR(255),
    username VARCHAR(50) NOT NULL,
    password VARCHAR(128) NOT NULL,
    cookie VARCHAR(500) NOT NULL,
    button_settings JSON NOT NULL,
    subscription_settings JSON NOT NULL,
    test_settings JSON NOT NULL,
    renewal_settings JSON NOT NULL,
    feature_settings JSON NOT NULL,
    PRIMARY KEY (code)
);

CREATE TABLE plans (
    id INT NOT NULL AUTO_INCREMENT,
    price FLOAT NOT NULL,
    storage FLOAT NOT NULL,
    duration INT NOT NULL,
    panel_code INT NOT NULL,
    plan_type VARCHAR(20) NOT NULL,
    data_limit_reset_strategy VARCHAR(20) NOT NULL,
    ip_limit INT NOT NULL,
    display_button_text TEXT,
    button_style VARCHAR(20),
    button_icon BIGINT,
    PRIMARY KEY (id)
);

CREATE TABLE receipt_hashes (
    id BIGINT NOT NULL AUTO_INCREMENT,
    phash VARCHAR(64) NOT NULL,
    transaction_id BIGINT,
    user_id BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX ix_receipt_hashes_phash ON receipt_hashes (phash);

CREATE TABLE services (
    code BIGINT NOT NULL AUTO_INCREMENT,
    username VARCHAR(64) NOT NULL,
    enable BOOLEAN NOT NULL,
    in_panel BIGINT,
    panel_userid BIGINT,
    id BIGINT,
    package_size BIGINT,
    createtime BIGINT,
    expiration_time BIGINT,
    warning INT NOT NULL,
    warning_time BIGINT,
    low_volume_notified BOOLEAN NOT NULL,
    expire_notified BOOLEAN NOT NULL,
    data_limit_reset_strategy VARCHAR(20) NOT NULL,
    ip_limit INT NOT NULL,
    is_test BOOLEAN,
    PRIMARY KEY (code)
);

CREATE TABLE settings (
    id BIGINT NOT NULL AUTO_INCREMENT,
    bot_mode BOOLEAN NOT NULL DEFAULT 1,
    sale_mode BOOLEAN NOT NULL DEFAULT 0,
    single_panel_buy_mode BOOLEAN NOT NULL DEFAULT 0,
    extension_mode BOOLEAN NOT NULL DEFAULT 0,
    test_mode BOOLEAN NOT NULL DEFAULT 0,
    test_panel_id BIGINT NOT NULL DEFAULT 0,
    test_phone_verify BOOLEAN NOT NULL DEFAULT 1,
    pay_mode BOOLEAN NOT NULL DEFAULT 0,
    ip_mode BOOLEAN NOT NULL DEFAULT 0,
    arz_mode BOOLEAN NOT NULL DEFAULT 0,
    upg_mode BOOLEAN NOT NULL DEFAULT 0,
    tamdid_mode BOOLEAN NOT NULL DEFAULT 0,
    qr_mode BOOLEAN NOT NULL DEFAULT 0,
    other_links_mode BOOLEAN NOT NULL DEFAULT 0,
    sub_mode BOOLEAN NOT NULL DEFAULT 0,
    change_link_mode BOOLEAN NOT NULL DEFAULT 0,
    copy_link_mode BOOLEAN NOT NULL DEFAULT 0,
    transfer_config_mode BOOLEAN NOT NULL DEFAULT 0,
    info_mode BOOLEAN NOT NULL DEFAULT 0,
    client_list_mode BOOLEAN NOT NULL DEFAULT 0,
    usage_chart_mode BOOLEAN NOT NULL DEFAULT 0,
    del_service_mode BOOLEAN NOT NULL DEFAULT 0,
    channel_lock BOOLEAN NOT NULL DEFAULT 0,
    arz_usd BIGINT DEFAULT 0,
    arz_trx BIGINT DEFAULT 0,
    arz_ton BIGINT DEFAULT 0,
    manual_auto_confirm BOOLEAN NOT NULL DEFAULT 0,
    manual_card_random_mode BOOLEAN NOT NULL DEFAULT 0,
    manual_deposit_min BIGINT NOT NULL DEFAULT 50000,
    manual_deposit_max BIGINT NOT NULL DEFAULT 2000000,
    crypto_deposit_min BIGINT NOT NULL DEFAULT 50000,
    crypto_deposit_max BIGINT NOT NULL DEFAULT 10000000,
    manual_bonus_enabled BOOLEAN NOT NULL DEFAULT 0,
    manual_bonus_percent INT NOT NULL DEFAULT 0,
    crypto_bonus_enabled BOOLEAN NOT NULL DEFAULT 0,
    crypto_bonus_percent INT NOT NULL DEFAULT 0,
    PRIMARY KEY (id)
);

CREATE TABLE transactions (
    id BIGINT NOT NULL AUTO_INCREMENT,
    user_id BIGINT NOT NULL,
    amount BIGINT NOT NULL,
    method VARCHAR(20) NOT NULL,
    status VARCHAR(20) NOT NULL,
    created_at BIGINT NOT NULL,
    completed_at BIGINT,
    message_id BIGINT,
    message_chat_id BIGINT,
    auto_approve_at BIGINT,
    auto_approve_rule_id BIGINT,
    PRIMARY KEY (id)
);

CREATE TABLE `user` (
    id BIGINT NOT NULL AUTO_INCREMENT,
    status VARCHAR(50),
    time_s BIGINT,
    ref BIGINT,
    number VARCHAR(20),
    amount BIGINT,
    invite INT,
    tested BOOLEAN,
    page INT,
    language VARCHAR(5) NOT NULL DEFAULT 'fa',
    last_dice_roll BIGINT,
    current_game_data VARCHAR(100),
    show_volume BOOLEAN NOT NULL DEFAULT 1,
    show_panel BOOLEAN NOT NULL DEFAULT 1,
    show_service_word BOOLEAN NOT NULL DEFAULT 1,
    show_config_name BOOLEAN NOT NULL DEFAULT 0,
    service_buttons_per_row INT NOT NULL DEFAULT 1,
    service_button_rows INT NOT NULL DEFAULT 5,
    PRIMARY KEY (id)
);

CREATE TABLE wallets (
    id BIGINT NOT NULL AUTO_INCREMENT,
    address TEXT NOT NULL,
    type TEXT NOT NULL,
    api_key TEXT,
    PRIMARY KEY (id)
);
