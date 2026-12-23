use super::ModuleSpec;
use super::admin;
use super::business;
use super::user::{
    self, balance, games, gift_codes, help, language, miniapp, navigation, payment, referral_earnings,
    services, settings, start, support, trial,
};

pub fn modules() -> Vec<ModuleSpec> {
    vec![
        ModuleSpec::new("user.start", start::setup)
            .required()
            .description("User start and home navigation"),
        ModuleSpec::new("user.balance", balance::setup)
            .required()
            .description("User balance and payment flow"),
        services::module_spec(),
        user::shop::spec(),
        user::reseller::MODULE,
        user::profile::MODULE,
        ModuleSpec::new(help::MODULE_NAME, help::setup)
            .required()
            .description(help::MODULE_DESCRIPTION),
        ModuleSpec::new(miniapp::MODULE_NAME, miniapp::setup).description(miniapp::MODULE_DESCRIPTION),
        ModuleSpec::new(navigation::MODULE_NAME, navigation::setup)
            .description(navigation::MODULE_DESCRIPTION),
        ModuleSpec::new(settings::MODULE_NAME, settings::setup)
            .required()
            .description(settings::MODULE_DESCRIPTION),
        ModuleSpec::new("user.language", language::setup)
            .required()
            .description("Language question and /language command"),
        ModuleSpec::new(games::MODULE_NAME, games::setup)
            .version("1.1.0")
            .description(games::MODULE_DESCRIPTION),
        ModuleSpec::new(gift_codes::MODULE_NAME, gift_codes::setup)
            .description(gift_codes::MODULE_DESCRIPTION),
        ModuleSpec::new(support::MODULE_NAME, support::setup)
            .required()
            .description(support::MODULE_DESCRIPTION),
        ModuleSpec::new(payment::MODULE_NAME, payment::setup)
            .required()
            .description(payment::MODULE_DESCRIPTION),
        ModuleSpec::new(trial::MODULE_NAME, trial::setup)
            .required()
            .description(trial::MODULE_DESCRIPTION),
        ModuleSpec::new(referral_earnings::MODULE_NAME, referral_earnings::setup)
            .order(referral_earnings::MODULE_ORDER)
            .required()
            .description(referral_earnings::MODULE_DESCRIPTION),
        ModuleSpec::new("admin.panels", admin::panels::setup).description("admin panel management flow"),
        ModuleSpec::new("admin.manage_user", admin::manage_user::setup)
            .required()
            .description("Admin user management flow"),
        ModuleSpec::new("admin.info_bot", admin::info_bot::setup)
            .description("Admin stats and info bot panel"),
        ModuleSpec::new("admin.plans", admin::plans::setup).description("Admin plan management flow"),
        ModuleSpec::new("admin.reseller_plans", admin::reseller_plans::setup)
            .order(1010)
            .description("Admin reseller plan management"),
        ModuleSpec::new("admin.admin_home", admin::admin_home::setup)
            .required()
            .description("Admin home panel shell"),
        ModuleSpec::new("admin.backup", admin::backup::setup)
            .description("Admin database backup and restore"),
        ModuleSpec::new("admin.bulk_increase", admin::bulk_increase::setup)
            .description("Admin bulk increase flow"),
        ModuleSpec::new("admin.channel_lock", admin::channel_lock::setup)
            .description("Admin channel lock flow"),
        ModuleSpec::new("admin.discounts", admin::discounts::setup)
            .required()
            .description("Admin discount code management"),
        ModuleSpec::new("admin.ir_gateways", admin::ir_gateways::setup)
            .description("Admin Iranian direct gateways settings (Zarinpal, Zibal, ...)"),
        ModuleSpec::new("admin.logs", admin::logs::setup).description("Admin log destination management"),
        ModuleSpec::new("admin.migration", admin::migration::setup)
            .description("Admin bot-to-bot data migration wizard"),
        ModuleSpec::new("admin.ping", admin::ping::setup)
            .order(10)
            .description("Admin ping command"),
        ModuleSpec::new("admin.referral", admin::referral::setup)
            .description("Admin referral system management"),
        ModuleSpec::new("admin.send2all", admin::send2all::setup)
            .required()
            .description("Admin broadcast flow"),
        ModuleSpec::new("admin.settings", admin::settings::setup).description("Admin settings flow"),
        ModuleSpec::new("admin.settings_payment", admin::settings_payment::setup)
            .required()
            .description("Admin payment settings flow"),
        ModuleSpec::new("admin.support", admin::support::setup).description("Admin support reply flow"),
        ModuleSpec::new("admin.tonpays", admin::tonpays::setup).description("Admin TonPays gateway settings"),
        ModuleSpec::new("admin.wallets", admin::wallets::setup).description("Admin wallet flow"),
        ModuleSpec::new("admin.webapp", admin::webapp::setup).description("Admin webapp launcher"),
        ModuleSpec::new("business.bot", business::bot::setup).required(),
        ModuleSpec::new("business.connection", business::connection::setup),
        ModuleSpec::new("business.message", business::message::setup)
            .description(business::message::MODULE_DESCRIPTION),
    ]
}
