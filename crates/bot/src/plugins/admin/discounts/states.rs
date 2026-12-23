pub const DISCOUNT_PER_PAGE: i64 = 10;

pub const DISCOUNT_CREATION_KEYS: [&str; 7] = [
    "discount_is_public",
    "discount_user_id",
    "discount_days",
    "discount_expiration_seconds",
    "discount_limit",
    "discount_manual_code",
    "discount_percent",
];

pub const DISCOUNT_ADMIN_STEPS: [&str; 13] = [
    "takhfif_select",
    "discount_info_view",
    "discount_user",
    "discount_code_input",
    "discount_days_custom",
    "discount_limit_custom",
    "discount_percent_custom",
    "discount_edit_code",
    "discount_edit_user",
    "discount_edit_percent_custom",
    "discount_edit_limit_custom",
    "discount_edit_user_limit_custom",
    "discount_extend_custom",
];

pub const DISCOUNT_INFO_STEPS: [&str; 2] = ["takhfif_select", "discount_info_view"];
