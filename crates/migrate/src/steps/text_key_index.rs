use sqlx::{Executor, MySqlConnection};

use crate::schema;

pub async fn run(conn: &mut MySqlConnection) -> anyhow::Result<()> {
    for index in schema::unique_indexes_on(conn, "bot_texts", "key").await? {
        let index = index.replace('`', "``");
        conn.execute(format!("ALTER TABLE bot_texts DROP INDEX `{index}`").as_str())
            .await?;
    }
    Ok(())
}
