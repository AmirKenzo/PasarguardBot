pub const LOG_MANAGEMENT_STEP: &str = "LogManagement";
pub const SHOW_LOG_STATUS_STEP: &str = "ShowLogStatus";

pub const SET_LOG_CHANNEL_PREFIX: &str = "SetLogChannel_";
pub const SET_LOG_SUPERGROUP_PREFIX: &str = "SetLogSupergroup_";
pub const SET_LOG_TOPIC_PREFIX: &str = "SetLogTopic_";

pub const LOG_INPUT_STEP_PREFIXES: [&str; 3] = [
    SET_LOG_CHANNEL_PREFIX,
    SET_LOG_SUPERGROUP_PREFIX,
    SET_LOG_TOPIC_PREFIX,
];

pub const SET_ALL_LOG_TYPE: &str = "all";

pub const BACK_TO_LOG_MANAGEMENT: &str = "BackToLogManagement";
pub const BACK_TO_ADMIN_PANEL: &str = "LogBackToAdmin";
pub const LOG_SHOW_STATUS: &str = "log_show_status";
pub const LOG_SET_ALL: &str = "log_set_all";
pub const LOG_LANGUAGE_TOGGLE: &str = "log_language_toggle";
pub const LOG_TYPE_PREFIX: &str = "log_type:";
pub const LOG_DEST_CHANNEL_PREFIX: &str = "log_dest_channel:";
pub const LOG_DEST_SUPERGROUP_PREFIX: &str = "log_dest_supergroup:";

pub const SUPERGROUP_CHAT_ID_KEY: &str = "supergroup_chat_id";

pub const ALL_LOG_TYPES: [&str; 9] = [
    "manual_card",
    "auto_card",
    "crypto",
    "reseller",
    "referral",
    "other",
    "backup",
    "app_files",
    "purchase",
];
