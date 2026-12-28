macro_rules! model {
    (
        $(#[$meta:meta])*
        $name:ident => $table:literal, pk = [$($pk:literal),* $(,)?] {
            $( $field:ident : $ty:ty = $column:literal, $kind:expr; )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, serde::Serialize)]
        pub struct $name {
            $( pub $field: $ty, )*
        }

        impl $crate::db::Model for $name {
            const TABLE: &'static str = $table;
            const PRIMARY_KEY: &'static [&'static str] = &[$($pk),*];
            const COLUMNS: &'static [$crate::db::Column] = &[
                $( $crate::db::Column {
                    name: $column,
                    kind: $kind,
                    nullable: <$ty as $crate::db::DbType>::NULLABLE,
                }, )*
            ];

            fn from_row(row: &sqlx::any::AnyRow) -> $crate::db::DbResult<Self> {
                Ok(Self {
                    $( $field: <$ty as $crate::db::DbType>::decode(row, $column)?, )*
                })
            }
        }
    };
}

pub mod consts;
pub mod enums;

pub mod app_files;
pub mod audit_log;
pub mod auto_card;
pub mod bot_reseller;
pub mod bot_text;
pub mod broadcast;
pub mod channels;
pub mod cryptopayments;
pub mod discount_codes;
pub mod help_buttons;
pub mod ir_gateway_payment;
pub mod keyboards;
pub mod log_channels;
pub mod manual_auto_approve_rule;
pub mod manual_card;
pub mod panels;
pub mod pending_configs;
pub mod plans;
pub mod receipt_hash;
pub mod referral;
pub mod reseller_accounts;
pub mod reseller_billing_snapshots;
pub mod reseller_events;
pub mod reseller_plans;
pub mod secrets;
pub mod services;
pub mod settings;
pub mod stars_transaction;
pub mod theme_pack;
pub mod tonpays_invoice;
pub mod transaction;
pub mod trial_record;
pub mod user;
pub mod wallet;
pub mod wallet_ledger;
pub mod webapp_theme;

pub use app_files::AppFile;
pub use audit_log::AuditLog;
pub use auto_card::AutoCard;
pub use bot_reseller::{
    BotReseller, BotResellerGrant, BotResellerService, BotResellerUsageHourly, BotResellerUser,
};
pub use bot_text::BotText;
pub use broadcast::BroadcastJob;
pub use channels::Channel;
pub use cryptopayments::CryptoPayments;
pub use discount_codes::{DiscountCode, DiscountCodeUse};
pub use help_buttons::HelpButton;
pub use ir_gateway_payment::IrGatewayPayment;
pub use keyboards::KeyboardButton;
pub use log_channels::LogChannel;
pub use manual_auto_approve_rule::ManualAutoApproveRule;
pub use manual_card::ManualCard;
pub use panels::Panels;
pub use pending_configs::PendingConfig;
pub use plans::Plan;
pub use receipt_hash::ReceiptHash;
pub use referral::{ReferralPayout, ReferralReward, ReferralSettings};
pub use reseller_accounts::ResellerAccount;
pub use reseller_billing_snapshots::ResellerBillingSnapshot;
pub use reseller_events::ResellerEvent;
pub use reseller_plans::ResellerPlan;
pub use secrets::Secret;
pub use services::Service;
pub use settings::Settings;
pub use stars_transaction::StarsTransaction;
pub use theme_pack::{ThemePack, ThemePackImport};
pub use tonpays_invoice::TonPaysInvoice;
pub use transaction::Transaction;
pub use trial_record::TrialRecord;
pub use user::User;
pub use wallet::Wallet;
pub use wallet_ledger::WalletLedgerEntry;
pub use webapp_theme::WebappTheme;
