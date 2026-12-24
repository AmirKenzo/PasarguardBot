use crate::revision::{Revision, Step};
use crate::steps::DataStep;

macro_rules! include_sql {
    ($name:literal) => {
        include_str!(concat!("../sql/", $name, ".sql"))
    };
}

pub const CHAIN: &[Revision] = &[
    Revision {
        id: "b85369de4f3f",
        steps: &[Step::Sql(include_sql!("b85369de4f3f_init"))],
    },
    Revision {
        id: "c0318902a99a",
        steps: &[Step::Sql(include_sql!("c0318902a99a_add_panel_auth_type_column"))],
    },
    Revision {
        id: "5f9663eadacb",
        steps: &[Step::Sql(include_sql!(
            "5f9663eadacb_add_reseller_sales_tables_and_settings"
        ))],
    },
    Revision {
        id: "2cf59a786504",
        steps: &[Step::Sql(include_sql!(
            "2cf59a786504_add_safe_mode_and_manual_card_visibility"
        ))],
    },
    Revision {
        id: "b96b89b8f07d",
        steps: &[Step::Sql(include_sql!(
            "b96b89b8f07d_add_backup_interval_hours_to_settings"
        ))],
    },
    Revision {
        id: "6dbb6a2ebe16",
        steps: &[
            Step::Sql(include_sql!("6dbb6a2ebe16_add_settings_sections")),
            Step::Data(DataStep::SettingsSections),
            Step::Sql(include_sql!("6dbb6a2ebe16_drop_settings_columns")),
        ],
    },
    Revision {
        id: "f8c4a91e2b7d",
        steps: &[
            Step::Sql(include_sql!("f8c4a91e2b7d_add_secrets_table")),
            Step::Data(DataStep::Secrets),
        ],
    },
    Revision {
        id: "a1b2c3d4e5f6",
        steps: &[Step::Sql(include_sql!(
            "a1b2c3d4e5f6_add_reseller_usage_cap_bytes"
        ))],
    },
    Revision {
        id: "aaf40eb795d5",
        steps: &[Step::Sql(include_sql!("aaf40eb795d5_add_hot_path_indexes"))],
    },
    Revision {
        id: "b1c2d3e4f5a6",
        steps: &[Step::Sql(include_sql!("b1c2d3e4f5a6_add_referral_system_tables"))],
    },
    Revision {
        id: "a4d7e2c1b908",
        steps: &[Step::Sql(include_sql!("a4d7e2c1b908_add_web_panel_tables"))],
    },
    Revision {
        id: "c9fe357f1c0d",
        steps: &[Step::Sql(include_sql!(
            "c9fe357f1c0d_rename_panel_audit_to_audit_logs"
        ))],
    },
    Revision {
        id: "d3a1f6c0b2e4",
        steps: &[Step::Sql(include_sql!(
            "d3a1f6c0b2e4_add_stars_transactions_table"
        ))],
    },
    Revision {
        id: "d8e1f4a2b6c7",
        steps: &[Step::Sql(include_sql!("d8e1f4a2b6c7_add_api_key_login_to_user"))],
    },
    Revision {
        id: "e7a9c3d5b1f2",
        steps: &[Step::Sql(include_sql!("e7a9c3d5b1f2_add_tonpays_invoices_table"))],
    },
    Revision {
        id: "2e61372da5e0",
        steps: &[Step::SqlOnExistingTables(include_sql!(
            "2e61372da5e0_add_unique_referral_reward_pair"
        ))],
    },
    Revision {
        id: "f3b8a1d6c2e4",
        steps: &[Step::Data(DataStep::GlassLabels)],
    },
    Revision {
        id: "a7d4c2e9f1b3",
        steps: &[Step::Sql(include_sql!(
            "a7d4c2e9f1b3_add_percentage_referral_reward"
        ))],
    },
    Revision {
        id: "c5e8b1f4a2d6",
        steps: &[Step::Sql(include_sql!("c5e8b1f4a2d6_add_referral_payouts"))],
    },
    Revision {
        id: "b4e7d2a9c1f3",
        steps: &[Step::Sql(include_sql!(
            "b4e7d2a9c1f3_add_reseller_events_and_hourly_minutes"
        ))],
    },
    Revision {
        id: "d7f2c8e4a1b6",
        steps: &[Step::Sql(include_sql!("d7f2c8e4a1b6_add_reseller_ledger_detail"))],
    },
    Revision {
        id: "a5e2c7f9d3b1",
        steps: &[
            Step::Sql(include_sql!("a5e2c7f9d3b1_add_reseller_billed_traffic")),
            Step::Data(DataStep::BilledTraffic),
        ],
    },
    Revision {
        id: "c8d4f2a6e9b3",
        steps: &[
            Step::Sql(include_sql!("c8d4f2a6e9b3_add_reseller_plan_addons")),
            Step::Data(DataStep::ExtraUserPrice),
        ],
    },
    Revision {
        id: "e2c6a9f4b8d1",
        steps: &[Step::Sql(include_sql!(
            "e2c6a9f4b8d1_add_ir_gateway_payments_table"
        ))],
    },
    Revision {
        id: "d4b7e1a9c3f6",
        steps: &[Step::SqlOnExistingTables(include_sql!(
            "d4b7e1a9c3f6_add_stars_status_created_index"
        ))],
    },
    Revision {
        id: "b9e3f7a1c5d2",
        steps: &[Step::SqlOnExistingTables(include_sql!(
            "b9e3f7a1c5d2_add_crypto_tx_hash"
        ))],
    },
    Revision {
        id: "24c2063023ee",
        steps: &[
            Step::SqlOnExistingTables(include_sql!("24c2063023ee_bot_texts_unique_key_lang")),
            Step::Data(DataStep::TextKeyIndex),
        ],
    },
    Revision {
        id: "7c1e5a9d2f40",
        steps: &[Step::Sql(include_sql!("7c1e5a9d2f40_add_theme_packs"))],
    },
    Revision {
        id: "9b4d2e7a1c63",
        steps: &[Step::Sql(include_sql!("9b4d2e7a1c63_add_webapp_themes"))],
    },
    Revision {
        id: "a3f7c2e9d4b6",
        steps: &[Step::Sql(include_sql!("a3f7c2e9d4b6_add_auto_card_table"))],
    },
    Revision {
        id: "b8e4d1f6c2a9",
        steps: &[Step::Sql(include_sql!("b8e4d1f6c2a9_add_bot_resellers"))],
    },
    Revision {
        id: "c4d7e2a9f1b6",
        steps: &[Step::SqlOnExistingTables(include_sql!(
            "c4d7e2a9f1b6_keyboard_buttons_text_en"
        ))],
    },
    Revision {
        id: "a5f2c8e1d4b7",
        steps: &[Step::Sql(include_sql!("a5f2c8e1d4b7_add_wallet_ledger_table"))],
    },
    Revision {
        id: "d6a3f9c1e7b5",
        steps: &[Step::SqlOnExistingTables(include_sql!(
            "d6a3f9c1e7b5_add_bot_reseller_renewal_alerts"
        ))],
    },
    Revision {
        id: "c7e1a4b90d52",
        steps: &[
            Step::Sql(include_sql!("c7e1a4b90d52_usdt_trc20_name")),
            // Releases 2.0.0 to 2.1.1 stopped halfway through this rename and then marked it as done.
            Step::Sql(include_sql!("c9fe357f1c0d_rename_panel_audit_to_audit_logs")),
        ],
    },
    Revision {
        id: "e4b7c1d9a2f5",
        steps: &[Step::Sql(include_sql!("e4b7c1d9a2f5_add_panel_type"))],
    },
    Revision {
        id: "a6d3f1b8c470",
        steps: &[Step::Sql(include_sql!("a6d3f1b8c470_add_pending_configs_table"))],
    },
    Revision {
        id: "b7e2d9c4a1f8",
        steps: &[Step::Sql(include_sql!(
            "b7e2d9c4a1f8_add_discount_per_user_limit"
        ))],
    },
    Revision {
        id: "c3f8a1d6e9b2",
        steps: &[Step::Sql(include_sql!("c3f8a1d6e9b2_add_service_period_start"))],
    },
    Revision {
        id: "f1c6b9d3e7a4",
        steps: &[Step::Sql(include_sql!("f1c6b9d3e7a4_add_trial_records"))],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statement::parse_file;

    #[test]
    fn every_statement_is_supported() {
        for revision in CHAIN {
            for sql in revision.steps.iter().filter_map(Step::sql) {
                for statement in parse_file(sql) {
                    statement.unwrap();
                }
            }
        }
    }
}
