use sqlx::{Connection, MySqlConnection};

use super::loose_json;

const DEFAULT_PRICE: i64 = 2000;

pub async fn run(conn: &mut MySqlConnection) -> anyhow::Result<()> {
    let mut tx = conn.begin().await?;
    let panels: Vec<(i64, String)> =
        sqlx::query_as("SELECT code, CAST(feature_settings AS CHAR) FROM panels")
            .fetch_all(&mut *tx)
            .await?;
    for (code, features) in panels {
        let Some(price) = price_per_user(&features) else {
            continue;
        };
        sqlx::query("UPDATE reseller_plans SET addon_user_price = ? WHERE panel_code = ?")
            .bind(price)
            .bind(code)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

fn price_per_user(features: &str) -> Option<i64> {
    let features = loose_json::object(features)?;
    let capacity = features.get("reseller_user_capacity")?.as_object()?;
    if !capacity.get("enabled").is_some_and(loose_json::is_on) {
        return None;
    }
    let price = match capacity.get("price_per_user") {
        None | Some(serde_json::Value::Null) => DEFAULT_PRICE,
        Some(price) => loose_json::to_int(price)?,
    };
    (price > 0).then_some(price)
}

#[cfg(test)]
mod tests {
    use super::price_per_user;

    #[test]
    fn reads_the_panel_price() {
        let price = |capacity: &str| price_per_user(&format!(r#"{{"reseller_user_capacity": {capacity}}}"#));
        assert_eq!(price(r#"{"enabled": true, "price_per_user": 3500}"#), Some(3500));
        assert_eq!(price(r#"{"enabled": 1, "price_per_user": "1500"}"#), Some(1500));
        assert_eq!(price(r#"{"enabled": true, "price_per_user": null}"#), Some(2000));
        assert_eq!(price(r#"{"enabled": true}"#), Some(2000));
        assert_eq!(price(r#"{"enabled": true, "price_per_user": -5}"#), None);
        assert_eq!(price(r#"{"enabled": true, "price_per_user": "free"}"#), None);
        assert_eq!(price(r#"{"enabled": false, "price_per_user": 3500}"#), None);
        assert_eq!(price("[]"), None);
        assert_eq!(price_per_user("not json"), None);
    }
}
