use sqlx::MySqlConnection;

pub async fn has_table(conn: &mut MySqlConnection, table: &str) -> sqlx::Result<bool> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = ?",
    )
    .bind(table)
    .fetch_one(conn)
    .await?;
    Ok(count > 0)
}

pub async fn has_column(conn: &mut MySqlConnection, table: &str, column: &str) -> sqlx::Result<bool> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.columns
         WHERE table_schema = DATABASE() AND table_name = ? AND column_name = ?",
    )
    .bind(table)
    .bind(column)
    .fetch_one(conn)
    .await?;
    Ok(count > 0)
}

pub async fn has_index(conn: &mut MySqlConnection, table: &str, index: &str) -> sqlx::Result<bool> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.statistics
         WHERE table_schema = DATABASE() AND table_name = ? AND index_name = ?",
    )
    .bind(table)
    .bind(index)
    .fetch_one(conn)
    .await?;
    Ok(count > 0)
}

pub async fn unique_indexes_on(
    conn: &mut MySqlConnection,
    table: &str,
    column: &str,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT CAST(index_name AS CHAR) FROM information_schema.statistics
         WHERE table_schema = DATABASE() AND table_name = ? AND non_unique = 0 AND index_name <> 'PRIMARY'
         GROUP BY index_name HAVING COUNT(*) = 1 AND MAX(column_name) = ?",
    )
    .bind(table)
    .bind(column)
    .fetch_all(conn)
    .await
}
