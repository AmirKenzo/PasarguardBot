use anyhow::{bail, ensure};
use sqlx::{Executor, MySqlConnection};

use crate::revision::Revision;
use crate::schema;

const TABLE: &str = "alembic_version";

pub async fn applied_count(conn: &mut MySqlConnection, chain: &[Revision]) -> anyhow::Result<usize> {
    let rows: Vec<String> = if schema::has_table(conn, TABLE).await? {
        sqlx::query_scalar("SELECT version_num FROM alembic_version")
            .fetch_all(&mut *conn)
            .await?
    } else {
        Vec::new()
    };
    match rows.as_slice() {
        [] => {
            refuse_lost_history(conn, chain).await?;
            Ok(0)
        }
        [current] => match chain.iter().position(|revision| revision.id == current) {
            Some(index) => Ok(index + 1),
            None => bail!(
                "the database is at revision {current:?}, which this version does not know; \
                 it was probably used with a newer version. Nothing was changed"
            ),
        },
        _ => bail!(
            "alembic_version must have one row but has {}: {}. Nothing was changed",
            rows.len(),
            rows.join(", ")
        ),
    }
}

// Running the history again over a finished database would overwrite prices and billing counters.
async fn refuse_lost_history(conn: &mut MySqlConnection, chain: &[Revision]) -> anyhow::Result<()> {
    for table in chain.iter().skip(1).flat_map(Revision::created_tables) {
        ensure!(
            !schema::has_table(conn, table).await?,
            "the database has the table {table} but alembic_version has no revision. Nothing was changed"
        );
    }
    Ok(())
}

pub async fn create_table(conn: &mut MySqlConnection) -> sqlx::Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS alembic_version (
            version_num VARCHAR(32) NOT NULL,
            CONSTRAINT alembic_version_pkc PRIMARY KEY (version_num)
        )",
    )
    .await?;
    Ok(())
}

pub async fn advance(conn: &mut MySqlConnection, from: Option<&str>, to: &str) -> anyhow::Result<()> {
    let query = match from {
        None => sqlx::query("INSERT INTO alembic_version (version_num) VALUES (?)").bind(to),
        Some(from) => sqlx::query("UPDATE alembic_version SET version_num = ? WHERE version_num = ?")
            .bind(to)
            .bind(from),
    };
    let changed = query.execute(conn).await?.rows_affected();
    ensure!(changed == 1, "alembic_version was changed by another process");
    Ok(())
}
