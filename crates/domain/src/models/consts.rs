pub mod bot_reseller {
    pub const GRANT_PENDING: &str = "pending";
    pub const GRANT_APPROVED: &str = "approved";
    pub const GRANT_REJECTED: &str = "rejected";
    pub const GRANT_REVOKED: &str = "revoked";

    pub const RESELLER_ACTIVE: &str = "active";
    pub const RESELLER_FROZEN: &str = "frozen";
    pub const RESELLER_SUSPENDED: &str = "suspended";

    pub const DISABLED_BY_SYSTEM: &str = "system";
    pub const DISABLED_BY_RESELLER: &str = "reseller";
    pub const DISABLED_BY_ADMIN: &str = "admin";

    pub const NAMING_TELEGRAM_ID: &str = "{id}";
}

pub mod secrets {
    pub const SECRET_CRYPTO_KEY: &str = "crypto_key";
    pub const SECRET_WEBHOOK: &str = "webhook_secret";
    pub const SECRET_SMS_WEBHOOK: &str = "sms_webhook_secret";
    pub const SECRET_NAMES: [&str; 3] = [SECRET_CRYPTO_KEY, SECRET_WEBHOOK, SECRET_SMS_WEBHOOK];
}

pub mod user_status {
    pub const BAN: &str = "ban";
    pub const BLOCKED_BOT: &str = "BlockedBot";
    pub const DELETE_ACCOUNT: &str = "DeleteAccount";
    pub const PERSISTENT: [&str; 3] = [BAN, BLOCKED_BOT, DELETE_ACCOUNT];
    pub const LEGACY: [&str; 3] = ["home", "start", "none"];
    pub const AUTO_CLEAR: [&str; 2] = [BLOCKED_BOT, DELETE_ACCOUNT];
}
