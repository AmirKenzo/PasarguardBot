use sqlx::{Connection, MySqlConnection};

use super::loose_json;
use crate::schema;

const BRACKETS: &str = include_str!("../../sql/f3b8a1d6c2e4_glass_brackets.txt");
const SWITCH: &str = "glass_buttons_mode";

pub async fn run(conn: &mut MySqlConnection) -> anyhow::Result<()> {
    if !schema::has_table(conn, "settings").await? {
        return Ok(());
    }
    let has_buttons = schema::has_table(conn, "keyboard_buttons").await?;
    // Without the switch a second run cannot tell that the labels still need the change.
    let mut tx = conn.begin().await?;
    if remove_switch(&mut tx).await? && has_buttons {
        restore_labels(&mut tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn remove_switch(conn: &mut MySqlConnection) -> sqlx::Result<bool> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, CAST(core_settings AS CHAR) FROM settings WHERE core_settings IS NOT NULL",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut was_on = false;
    for (id, raw) in rows {
        let Some(mut core) = loose_json::object(&raw) else {
            continue;
        };
        let Some(switch) = core.shift_remove(SWITCH) else {
            continue;
        };
        was_on |= loose_json::is_on(&switch);
        sqlx::query("UPDATE settings SET core_settings = ? WHERE id = ?")
            .bind(serde_json::Value::Object(core).to_string())
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(was_on)
}

async fn restore_labels(conn: &mut MySqlConnection) -> sqlx::Result<()> {
    let labels: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, button_text FROM keyboard_buttons
         WHERE button_key LIKE 'bt.menu_%' AND (button_style IS NULL OR button_style <> 'glass')",
    )
    .fetch_all(&mut *conn)
    .await?;
    for (id, label) in labels {
        let plain = without_brackets(&label);
        if !plain.is_empty() && plain != label {
            sqlx::query("UPDATE keyboard_buttons SET button_text = ? WHERE id = ?")
                .bind(plain)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

fn without_brackets(label: &str) -> &str {
    let label = label.trim();
    label
        .strip_prefix(|c| BRACKETS.starts_with(c))
        .and_then(|rest| rest.strip_suffix(|c| BRACKETS.trim_end().ends_with(c)))
        .map_or(label, str::trim)
}

#[cfg(test)]
mod tests {
    use super::without_brackets;

    #[test]
    fn removes_only_a_full_pair() {
        assert_eq!(without_brackets(" 「 Buy 」 "), "Buy");
        assert_eq!(without_brackets("「Buy"), "「Buy");
        assert_eq!(without_brackets("Buy"), "Buy");
        assert_eq!(without_brackets("「」"), "");
    }
}
