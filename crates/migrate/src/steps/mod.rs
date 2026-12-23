mod billed_traffic;
mod extra_user_price;
mod glass_labels;
mod loose_json;
mod secrets;
mod settings_sections;
mod text_key_index;

use sqlx::MySqlConnection;

use crate::legacy_secrets::LegacySecrets;

pub enum DataStep {
    SettingsSections,
    Secrets,
    GlassLabels,
    BilledTraffic,
    ExtraUserPrice,
    TextKeyIndex,
}

impl DataStep {
    pub async fn run(&self, conn: &mut MySqlConnection, secrets: &LegacySecrets) -> anyhow::Result<()> {
        match self {
            Self::SettingsSections => settings_sections::run(conn).await,
            Self::Secrets => secrets::run(conn, secrets).await,
            Self::GlassLabels => glass_labels::run(conn).await,
            Self::BilledTraffic => billed_traffic::run(conn).await,
            Self::ExtraUserPrice => extra_user_price::run(conn).await,
            Self::TextKeyIndex => text_key_index::run(conn).await,
        }
    }
}
