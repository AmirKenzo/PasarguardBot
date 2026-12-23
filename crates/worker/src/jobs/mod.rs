use std::time::Duration;

use pgb_services::lifecycle::{expiration, low_volume};
use pgb_services::payments::{crypto, expiry, ir_gateways, manual_card, tonpays};
use pgb_services::{bot_reseller, panels, pricing, reseller};

use crate::scheduler::Job;

mod audit;
pub mod backup;

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;

macro_rules! job {
    ($id:literal, $secs:expr, $path:path) => {
        Job {
            id: $id,
            interval: Duration::from_secs($secs),
            run: |ctx| Box::pin($path(ctx)),
        }
    };
}

pub fn jobs() -> Vec<Job> {
    vec![
        job!(
            "service_expiration_handler",
            MINUTE,
            expiration::handle_service_expiration
        ),
        job!("check_low_volume", MINUTE, low_volume::check_low_volume),
        job!(
            "import_approved_configs",
            MINUTE,
            panels::config_import::import_approved_configs
        ),
        job!(
            "find_new_configs",
            10 * MINUTE,
            panels::config_import::find_new_configs
        ),
        job!("get_cookies", 5 * MINUTE, panels::cookie_refresh::get_cookies),
        job!(
            "get_prices_and_update",
            10 * MINUTE,
            pricing::rates::get_prices_and_update
        ),
        job!("auto_confirm_job", MINUTE, manual_card::auto_confirm),
        job!("trx_checking", MINUTE, crypto::check_trx),
        job!("usdt_checking", MINUTE, crypto::check_usdt),
        job!("ton_checking", MINUTE, crypto::check_ton),
        job!("usdt_networks_checking", MINUTE, crypto::check_usdt_networks),
        job!("pol_checking", MINUTE, crypto::check_pol),
        job!("nano_checking", MINUTE, crypto::check_nano),
        job!("tonpays_checking", MINUTE, tonpays::check_payments),
        job!("ir_gateways_checking", MINUTE, ir_gateways::check_payments),
        job!(
            "expire_star_transactions",
            MINUTE,
            expiry::expire_star_transactions
        ),
        job!(
            "expire_auto_card_invoices",
            MINUTE,
            expiry::expire_auto_card_invoices
        ),
        job!(
            "reseller_billing",
            MINUTE,
            reseller::billing::run_reseller_billing
        ),
        job!(
            "bot_reseller_billing",
            MINUTE,
            bot_reseller::billing::run_bot_reseller_billing
        ),
        job!(
            "bot_reseller_renewal_alert",
            10 * MINUTE,
            bot_reseller::renewals::run_bot_reseller_renewal_alert
        ),
        job!(
            "reseller_low_balance_warning",
            5 * MINUTE,
            reseller::low_balance::run_reseller_low_balance_warning
        ),
        job!(
            "reseller_expiry_reminder",
            10 * MINUTE,
            reseller::expiry_reminder::run_reseller_expiry_reminder
        ),
        job!("purge_old_audit_logs", 6 * HOUR, audit::purge_old_audit_logs),
    ]
}
