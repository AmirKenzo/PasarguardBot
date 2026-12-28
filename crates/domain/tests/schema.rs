#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::TestDb;
use pgb_domain::db::{ColKind, Model, get_opt_string_at, select_sql};
use pgb_domain::models::*;
use sqlx::Row;

struct SchemaColumn {
    data_type: String,
    column_type: String,
    json: bool,
    nullable: bool,
    primary: bool,
}

type Schema = BTreeMap<String, BTreeMap<String, SchemaColumn>>;

async fn read_schema(test: &TestDb) -> Schema {
    let rows = sqlx::query(
        "SELECT CAST(c.table_name AS CHAR), CAST(c.column_name AS CHAR), CAST(c.data_type AS CHAR), \
         CAST(c.column_type AS CHAR), CAST(c.is_nullable AS CHAR), CAST(c.column_key AS CHAR), \
         CAST(EXISTS(SELECT 1 FROM information_schema.check_constraints k \
         WHERE k.constraint_schema = c.table_schema AND k.table_name = c.table_name \
         AND k.check_clause LIKE CONCAT('%json_valid(`', c.column_name, '`)%')) AS SIGNED) \
         FROM information_schema.columns c WHERE c.table_schema = DATABASE()",
    )
    .fetch_all(test.db.pool())
    .await
    .unwrap();
    let mut schema = Schema::new();
    for row in rows {
        let text = |index: usize| get_opt_string_at(&row, index).unwrap().unwrap();
        let data_type = text(2);
        let column = SchemaColumn {
            json: data_type == "json" || row.get::<i64, _>(6) == 1,
            data_type,
            column_type: text(3),
            nullable: text(4) == "YES",
            primary: text(5) == "PRI",
        };
        schema.entry(text(0)).or_default().insert(text(1), column);
    }
    schema
}

fn kind_matches(kind: ColKind, column: &SchemaColumn) -> bool {
    let data_type = column.data_type.as_str();
    match kind {
        ColKind::Bool => column.column_type == "tinyint(1)",
        ColKind::Int => matches!(data_type, "bigint" | "int" | "smallint"),
        ColKind::Float => matches!(data_type, "float" | "double"),
        ColKind::Json => column.json,
        ColKind::DateTime => data_type == "datetime",
        ColKind::Text => {
            !column.json && matches!(data_type, "varchar" | "char" | "text" | "mediumtext" | "longtext")
        }
    }
}

fn compare<M: Model>(schema: &mut Schema, problems: &mut Vec<String>) {
    let table = M::TABLE;
    let Some(mut columns) = schema.remove(table) else {
        problems.push(format!("{table}: not in the schema"));
        return;
    };
    let primary: BTreeSet<&str> = columns
        .iter()
        .filter(|(_, column)| column.primary)
        .map(|(name, _)| name.as_str())
        .collect();
    if primary != M::PRIMARY_KEY.iter().copied().collect() {
        problems.push(format!("{table}: primary key is {primary:?}"));
    }
    for column in M::COLUMNS {
        let name = column.name;
        let Some(stored) = columns.remove(name) else {
            problems.push(format!("{table}.{name}: not in the schema"));
            continue;
        };
        if !kind_matches(column.kind, &stored) {
            problems.push(format!(
                "{table}.{name}: {:?} for {}",
                column.kind, stored.column_type
            ));
        }
        if column.nullable != stored.nullable {
            problems.push(format!("{table}.{name}: nullable is {}", stored.nullable));
        }
    }
    problems.extend(
        columns
            .into_keys()
            .map(|name| format!("{table}.{name}: not in the model")),
    );
}

fn sample(column: &SchemaColumn, seed: usize) -> String {
    match column.data_type.as_str() {
        _ if column.json => format!("'{{\"seed\":{seed}}}'"),
        "datetime" => "'2025-01-02 03:04:05.123456'".into(),
        "tinyint" => "1".into(),
        "float" | "double" => "1.5".into(),
        "bigint" | "int" | "smallint" => seed.to_string(),
        _ => format!("'{}'", seed % 10),
    }
}

async fn read_rows<M: Model>(test: &TestDb, schema: &Schema) {
    let columns = &schema[M::TABLE];
    for (seed, full) in [(1, true), (2, false)] {
        let (names, values): (Vec<_>, Vec<_>) = columns
            .iter()
            .map(|(name, column)| {
                let value = if full || !column.nullable {
                    sample(column, seed)
                } else {
                    "NULL".into()
                };
                (format!("`{name}`"), value)
            })
            .unzip();
        let sql = format!(
            "INSERT INTO `{}` ({}) VALUES ({})",
            M::TABLE,
            names.join(", "),
            values.join(", ")
        );
        sqlx::query(&sql).execute(test.db.pool()).await.unwrap();
    }
    let sql = select_sql::<M>(test.db.dialect(), "");
    let rows = sqlx::query(&sql).fetch_all(test.db.pool()).await.unwrap();
    assert_eq!(rows.len(), 2, "{}", M::TABLE);
    for row in &rows {
        if let Err(err) = M::from_row(row) {
            panic!("{}: {err}", M::TABLE);
        }
    }
}

macro_rules! for_each_model {
    ($test:ident, $schema:ident, $problems:ident, [$($model:ident),* $(,)?]) => {
        $( read_rows::<$model>(&$test, &$schema).await; )*
        $( compare::<$model>(&mut $schema, &mut $problems); )*
    };
}

#[tokio::test]
async fn models_match_the_schema() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let mut schema = read_schema(&test).await;
    let mut problems = Vec::new();
    for_each_model!(
        test,
        schema,
        problems,
        [
            AppFile,
            AuditLog,
            AutoCard,
            BotReseller,
            BotResellerGrant,
            BotResellerService,
            BotResellerUsageHourly,
            BotResellerUser,
            BotText,
            BroadcastJob,
            Channel,
            CryptoPayments,
            DiscountCode,
            DiscountCodeUse,
            HelpButton,
            IrGatewayPayment,
            KeyboardButton,
            LogChannel,
            ManualAutoApproveRule,
            ManualCard,
            Panels,
            PendingConfig,
            Plan,
            ReceiptHash,
            ReferralPayout,
            ReferralReward,
            ReferralSettings,
            ResellerAccount,
            ResellerBillingSnapshot,
            ResellerEvent,
            ResellerPlan,
            Secret,
            Service,
            Settings,
            StarsTransaction,
            ThemePack,
            ThemePackImport,
            TonPaysInvoice,
            Transaction,
            TrialRecord,
            User,
            Wallet,
            WalletLedgerEntry,
            WebappTheme,
        ]
    );
    schema.remove("alembic_version");
    problems.extend(schema.into_keys().map(|table| format!("{table}: no model")));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    test.drop().await;
}
