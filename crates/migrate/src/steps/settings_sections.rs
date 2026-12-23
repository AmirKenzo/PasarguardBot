use serde_json::{Map, Value, json};
use sqlx::mysql::MySqlRow;
use sqlx::{Connection, MySqlConnection, Row};

use crate::schema;

#[derive(Clone, Copy)]
enum Kind {
    Flag,
    Number,
    Text,
}

use Kind::{Flag, Number, Text};

const SECTIONS: &[(&str, &[(&str, Kind)])] = &[
    (
        "core_settings",
        &[
            ("bot_mode", Flag),
            ("sale_mode", Flag),
            ("single_panel_buy_mode", Flag),
            ("channel_lock", Flag),
            ("ip_mode", Flag),
            ("backup_interval_hours", Number),
        ],
    ),
    (
        PAYMENT_SETTINGS,
        &[
            ("pay_mode", Flag),
            ("arz_mode", Flag),
            ("manual_card_visibility", Text),
            ("manual_auto_confirm", Flag),
            ("manual_card_random_mode", Flag),
            ("manual_deposit_min", Number),
            ("manual_deposit_max", Number),
            ("crypto_deposit_min", Number),
            ("crypto_deposit_max", Number),
            ("manual_bonus_enabled", Flag),
            ("manual_bonus_percent", Number),
            ("crypto_bonus_enabled", Flag),
            ("crypto_bonus_percent", Number),
            ("arz_usd", Number),
            ("arz_trx", Number),
            ("arz_ton", Number),
        ],
    ),
    (
        "purchase_settings",
        &[
            ("extension_mode", Flag),
            ("upg_mode", Flag),
            ("tamdid_mode", Flag),
            ("test_mode", Flag),
            ("test_panel_id", Number),
            ("test_phone_verify", Flag),
        ],
    ),
    (
        "service_tools_settings",
        &[
            ("qr_mode", Flag),
            ("sub_mode", Flag),
            ("other_links_mode", Flag),
            ("client_list_mode", Flag),
            ("usage_chart_mode", Flag),
            ("change_link_mode", Flag),
            ("copy_link_mode", Flag),
            ("transfer_config_mode", Flag),
            ("info_mode", Flag),
            ("del_service_mode", Flag),
        ],
    ),
    (
        "reseller_settings",
        &[
            ("reseller_sale_mode", Flag),
            ("reseller_min_wallet_balance", Number),
        ],
    ),
];

const PAYMENT_SETTINGS: &str = "payment_settings";

// A filled section may come from an interrupted run that already dropped some of the old columns.
pub async fn run(conn: &mut MySqlConnection) -> anyhow::Result<()> {
    let sections = remaining_columns(conn).await?;
    if sections.iter().all(|(_, columns)| columns.is_empty()) {
        return Ok(());
    }
    let mut tx = conn.begin().await?;
    for (section, columns) in sections {
        let names: String = columns.iter().map(|(name, _)| format!(", {name}")).collect();
        let rows = sqlx::query(&format!("SELECT id{names} FROM settings WHERE {section} IS NULL"))
            .fetch_all(&mut *tx)
            .await?;
        for row in rows {
            let mut values = read_columns(&row, &columns)?;
            if section == PAYMENT_SETTINGS {
                values.insert("pay_phone_verify".into(), Value::Bool(true));
            }
            sqlx::query(&format!("UPDATE settings SET {section} = ? WHERE id = ?"))
                .bind(Value::Object(values).to_string())
                .bind(row.try_get::<i64, _>("id")?)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

type Columns = Vec<(&'static str, Kind)>;

async fn remaining_columns(conn: &mut MySqlConnection) -> sqlx::Result<Vec<(&'static str, Columns)>> {
    let mut sections = Vec::with_capacity(SECTIONS.len());
    for &(section, columns) in SECTIONS {
        let mut remaining = Columns::new();
        for &(name, kind) in columns {
            if schema::has_column(conn, "settings", name).await? {
                remaining.push((name, kind));
            }
        }
        sections.push((section, remaining));
    }
    Ok(sections)
}

fn read_columns(row: &MySqlRow, columns: &Columns) -> sqlx::Result<Map<String, Value>> {
    columns
        .iter()
        .map(|&(name, kind)| {
            let value = match kind {
                Flag => json!(row.try_get::<Option<i64>, _>(name)?.map(|flag| flag != 0)),
                Number => json!(row.try_get::<Option<i64>, _>(name)?),
                Text => json!(row.try_get::<Option<String>, _>(name)?),
            };
            Ok((name.to_owned(), value))
        })
        .collect()
}
