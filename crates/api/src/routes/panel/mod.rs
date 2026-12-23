pub mod audit;
pub mod bot_resellers;
pub mod broadcast;
pub mod channels;
pub mod dashboard;
pub mod discounts;
pub mod help_buttons;
pub mod keyboard;
pub mod panels;
pub mod payments;
pub mod plans;
pub mod pwa;
pub mod referral;
pub mod reports;
pub mod reseller_insights;
pub mod reseller_settings;
pub mod resellers;
pub mod services;
pub mod settings;
pub mod texts;
mod tg_files;
pub mod theme_pack;
pub mod tools;
pub mod transactions;
pub mod users;
pub mod webapp_theme;

use crate::routing::Router;

pub fn router() -> Router {
    Router::new()
        .include(dashboard::router())
        .include(users::router())
        .include(services::router())
        .include(transactions::router())
        .include(payments::router())
        .include(panels::router())
        .include(plans::router())
        .include(resellers::router())
        .include(bot_resellers::router())
        .include(reseller_insights::router())
        .include(reseller_settings::router())
        .include(discounts::router())
        .include(referral::router())
        .include(broadcast::router())
        .include(channels::router())
        .include(texts::router())
        .include(keyboard::router())
        .include(help_buttons::router())
        .include(theme_pack::router())
        .include(webapp_theme::router())
        .include(settings::router())
        .include(pwa::router())
        .include(reports::router())
        .include(tools::router())
        .include(audit::router())
}
