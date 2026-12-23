pub const STEP_PANEL: &str = "panel";
pub const STEP_MTO_USER: &str = "MToUser";
pub const STEP_MTO_USER_INFO: &str = "MToUserInfo";
pub const STEP_ADMIN_ENTER_USERNAME: &str = "admin_enter_username";
pub const STEP_CREATE_CONFIG_GB: &str = "CreateConfigFor_GB";
pub const STEP_GB_CONFIG: &str = "GBConfig";
pub const STEP_TIME_CONFIG: &str = "TimeConfig";
pub const STEP_ADMIN_CONFIG_VOLUME_INPUT: &str = "AdminConfigVolumeInput";
pub const STEP_ADMIN_CONFIG_TIME_INPUT: &str = "AdminConfigTimeInput";
pub const STEP_ADMIN_BULK_DELETE: &str = "AdminBulkDeleteConfigs";
pub const STEP_ADMIN_SEARCH_CONFIG: &str = "AdminSearchConfig";
pub const STEP_CONFIRM_USER_PHONE: &str = "confirmUserPhone";
pub const STEP_ADMIN_RESELLER_USAGE_CAP_INPUT: &str = "AdminResellerUsageCapInput";

pub const ADMIN_SERVICE_LIST_PREFIX: &str = "BackToServiceListAdmin";

pub const STEP_ADMIN_RESELLER_TOOL: &str = "AdminResellerToolInput";
pub const RESELLER_TOOL_USER_KEY: &str = "AdminResellerToolUserId";
pub const RESELLER_TOOL_CODE_KEY: &str = "AdminResellerToolCode";
pub const RESELLER_TOOL_KIND_KEY: &str = "AdminResellerToolKind";
pub const RESELLER_TOOL_KINDS: [&str; 4] = ["volume_set", "volume_add", "days", "maxusers"];

pub const USAGE_CAP_USER_KEY: &str = "AdminResellerUsageCapUserId";
pub const USAGE_CAP_CODE_KEY: &str = "AdminResellerUsageCapCode";

pub const MANAGE_USER_SERVICE_CALLBACK_PREFIXES: [&str; 10] = [
    "DeleteServiceAdmin:",
    "DeleteServiceAdmin_confirm:",
    "service_info_admin:",
    "AdminConfigToggle:",
    "AdminConfigVolumeCustom:",
    "AdminConfigVolume:",
    "AdminConfigTimeCustom:",
    "AdminConfigTime:",
    "CreateConfigFor:",
    "MakeConfig:",
];
