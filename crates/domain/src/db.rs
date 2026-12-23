use std::fmt::Write as _;

use pgb_core::Db;
use pgb_core::db::Dialect;
use pgb_core::encoding::py_json_dumps;
use serde_json::Value;
use sqlx::any::{AnyArguments, AnyRow, AnyTypeInfoKind};
use sqlx::query::Query;
use sqlx::{Any, AnyConnection, Decode, Row, ValueRef as _};

pub type DbResult<T> = Result<T, sqlx::Error>;

pub type AnyQuery<'q> = Query<'q, Any, AnyArguments<'q>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColKind {
    Int,
    Bool,
    Float,
    Text,
    Json,
    DateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Column {
    pub name: &'static str,
    pub kind: ColKind,
    pub nullable: bool,
}

pub trait Model: Sized {
    const TABLE: &'static str;
    const PRIMARY_KEY: &'static [&'static str];
    const COLUMNS: &'static [Column];

    fn from_row(row: &AnyRow) -> DbResult<Self>;

    fn column_kind(name: &str) -> Option<ColKind> {
        Self::COLUMNS
            .iter()
            .find(|column| column.name == name)
            .map(|column| column.kind)
    }
}

pub fn quote(dialect: Dialect, ident: &str) -> String {
    match dialect {
        Dialect::MySql => format!("`{ident}`"),
    }
}

pub fn select_expr(dialect: Dialect, alias: Option<&str>, column: &Column) -> String {
    let mut target = String::new();
    if let Some(alias) = alias {
        target.push_str(alias);
        target.push('.');
    }
    target.push_str(&quote(dialect, column.name));
    let cast = match column.kind {
        ColKind::Bool => Some("SIGNED"),
        ColKind::Json | ColKind::DateTime => Some("CHAR"),
        _ => None,
    };
    match cast {
        Some(sql_type) => format!("CAST({target} AS {sql_type}) AS {}", quote(dialect, column.name)),
        None if alias.is_some() => format!("{target} AS {}", quote(dialect, column.name)),
        None => target,
    }
}

pub fn select_list<M: Model>(dialect: Dialect, alias: Option<&str>) -> String {
    let mut out = String::new();
    for (index, column) in M::COLUMNS.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(&select_expr(dialect, alias, column));
    }
    out
}

pub fn select_sql<M: Model>(dialect: Dialect, tail: &str) -> String {
    let mut sql = format!(
        "SELECT {} FROM {}",
        select_list::<M>(dialect, None),
        quote(dialect, M::TABLE)
    );
    if !tail.is_empty() {
        sql.push(' ');
        sql.push_str(tail);
    }
    sql
}

pub fn for_update(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::MySql => " FOR UPDATE",
    }
}

pub fn int_aggregate(dialect: Dialect, expr: &str) -> String {
    match dialect {
        Dialect::MySql => format!("CAST({expr} AS SIGNED)"),
    }
}

pub fn float_aggregate(dialect: Dialect, expr: &str) -> String {
    match dialect {
        Dialect::MySql => format!("CAST({expr} AS DOUBLE)"),
    }
}

pub fn placeholders(count: usize) -> String {
    let mut out = String::with_capacity(count * 3);
    for index in 0..count {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('?');
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    Int(Option<i64>),
    Float(Option<f64>),
    Bool(Option<bool>),
    Text(Option<String>),
}

impl SqlValue {
    pub fn json(value: &Value) -> Self {
        SqlValue::Text(Some(py_json_dumps(value)))
    }

    pub fn json_opt(value: Option<&Value>) -> Self {
        SqlValue::Text(value.map(py_json_dumps))
    }

    pub fn null_int() -> Self {
        SqlValue::Int(None)
    }

    pub fn null_text() -> Self {
        SqlValue::Text(None)
    }
}

impl From<i64> for SqlValue {
    fn from(value: i64) -> Self {
        SqlValue::Int(Some(value))
    }
}
impl From<Option<i64>> for SqlValue {
    fn from(value: Option<i64>) -> Self {
        SqlValue::Int(value)
    }
}
impl From<i32> for SqlValue {
    fn from(value: i32) -> Self {
        SqlValue::Int(Some(i64::from(value)))
    }
}
impl From<f64> for SqlValue {
    fn from(value: f64) -> Self {
        SqlValue::Float(Some(value))
    }
}
impl From<Option<f64>> for SqlValue {
    fn from(value: Option<f64>) -> Self {
        SqlValue::Float(value)
    }
}
impl From<bool> for SqlValue {
    fn from(value: bool) -> Self {
        SqlValue::Bool(Some(value))
    }
}
impl From<Option<bool>> for SqlValue {
    fn from(value: Option<bool>) -> Self {
        SqlValue::Bool(value)
    }
}
impl From<String> for SqlValue {
    fn from(value: String) -> Self {
        SqlValue::Text(Some(value))
    }
}
impl From<&str> for SqlValue {
    fn from(value: &str) -> Self {
        SqlValue::Text(Some(value.to_string()))
    }
}
impl From<Option<String>> for SqlValue {
    fn from(value: Option<String>) -> Self {
        SqlValue::Text(value)
    }
}
impl From<Option<&str>> for SqlValue {
    fn from(value: Option<&str>) -> Self {
        SqlValue::Text(value.map(str::to_string))
    }
}

pub fn bind_value<'q>(query: AnyQuery<'q>, value: SqlValue) -> AnyQuery<'q> {
    match value {
        SqlValue::Int(v) => query.bind(v),
        SqlValue::Float(v) => query.bind(v),
        SqlValue::Bool(v) => query.bind(v),
        SqlValue::Text(v) => query.bind(v),
    }
}

pub fn bind_all<'q>(mut query: AnyQuery<'q>, values: Vec<SqlValue>) -> AnyQuery<'q> {
    for value in values {
        query = bind_value(query, value);
    }
    query
}

pub async fn fetch_models<M: Model>(
    db: &Db,
    conn: &mut AnyConnection,
    tail: &str,
    binds: Vec<SqlValue>,
) -> DbResult<Vec<M>> {
    let sql = select_sql::<M>(db.dialect(), tail);
    let sql = db.sql(&sql);
    let rows = bind_all(sqlx::query(&sql), binds).fetch_all(conn).await?;
    rows.iter().map(M::from_row).collect()
}

pub async fn fetch_model<M: Model>(
    db: &Db,
    conn: &mut AnyConnection,
    tail: &str,
    binds: Vec<SqlValue>,
) -> DbResult<Option<M>> {
    let sql = select_sql::<M>(db.dialect(), tail);
    let sql = db.sql(&sql);
    let row = bind_all(sqlx::query(&sql), binds).fetch_optional(conn).await?;
    row.as_ref().map(M::from_row).transpose()
}

pub async fn insert<M: Model>(
    db: &Db,
    conn: &mut AnyConnection,
    values: Vec<(&str, SqlValue)>,
) -> DbResult<Option<i64>> {
    let dialect = db.dialect();
    let mut columns = String::new();
    let mut marks = String::new();
    let mut binds = Vec::with_capacity(values.len());
    for (index, (name, value)) in values.into_iter().enumerate() {
        if index > 0 {
            columns.push_str(", ");
            marks.push_str(", ");
        }
        columns.push_str(&quote(dialect, name));
        marks.push('?');
        binds.push(value);
    }
    let sql = format!(
        "INSERT INTO {} ({columns}) VALUES ({marks})",
        quote(dialect, M::TABLE)
    );
    let single_pk = match M::PRIMARY_KEY {
        [pk] if M::column_kind(pk) == Some(ColKind::Int) => Some(*pk),
        _ => None,
    };
    let sql = db.sql(&sql);
    let result = bind_all(sqlx::query(&sql), binds).execute(conn).await?;
    Ok(single_pk.and(result.last_insert_id()))
}

pub async fn update<M: Model>(
    db: &Db,
    conn: &mut AnyConnection,
    set: Vec<(&str, SqlValue)>,
    where_tail: &str,
    where_binds: Vec<SqlValue>,
) -> DbResult<u64> {
    if set.is_empty() {
        return Ok(0);
    }
    let dialect = db.dialect();
    let mut assignments = String::new();
    let mut binds = Vec::with_capacity(set.len() + where_binds.len());
    for (index, (name, value)) in set.into_iter().enumerate() {
        if index > 0 {
            assignments.push_str(", ");
        }
        let _ = write!(assignments, "{} = ?", quote(dialect, name));
        binds.push(value);
    }
    binds.extend(where_binds);
    let mut sql = format!("UPDATE {} SET {assignments}", quote(dialect, M::TABLE));
    if !where_tail.is_empty() {
        sql.push(' ');
        sql.push_str(where_tail);
    }
    let sql = db.sql(&sql);
    Ok(bind_all(sqlx::query(&sql), binds)
        .execute(conn)
        .await?
        .rows_affected())
}

pub async fn delete<M: Model>(
    db: &Db,
    conn: &mut AnyConnection,
    where_tail: &str,
    binds: Vec<SqlValue>,
) -> DbResult<u64> {
    let sql = format!("DELETE FROM {} {where_tail}", quote(db.dialect(), M::TABLE));
    let sql = db.sql(&sql);
    Ok(bind_all(sqlx::query(&sql), binds)
        .execute(conn)
        .await?
        .rows_affected())
}

pub async fn fetch_int(
    db: &Db,
    conn: &mut AnyConnection,
    sql: &str,
    binds: Vec<SqlValue>,
) -> DbResult<Option<i64>> {
    let sql = db.sql(sql);
    let row = bind_all(sqlx::query(&sql), binds).fetch_optional(conn).await?;
    match row {
        Some(row) => get_opt_i64_at(&row, 0),
        None => Ok(None),
    }
}

fn decode_err(column: &str, message: impl Into<String>) -> sqlx::Error {
    sqlx::Error::ColumnDecode {
        index: column.to_string(),
        source: message.into().into(),
    }
}

fn decode_raw<'r, T: Decode<'r, Any>>(raw: sqlx::any::AnyValueRef<'r>, column: &str) -> DbResult<T> {
    T::decode(raw).map_err(|source| sqlx::Error::ColumnDecode {
        index: column.to_string(),
        source,
    })
}

fn opt_i64_from(raw: sqlx::any::AnyValueRef<'_>, column: &str) -> DbResult<Option<i64>> {
    if raw.is_null() {
        return Ok(None);
    }
    let kind = raw.type_info().kind();
    let value = match kind {
        AnyTypeInfoKind::Bool => i64::from(decode_raw::<bool>(raw, column)?),
        AnyTypeInfoKind::SmallInt | AnyTypeInfoKind::Integer | AnyTypeInfoKind::BigInt => {
            decode_raw::<i64>(raw, column)?
        }
        AnyTypeInfoKind::Real | AnyTypeInfoKind::Double => decode_raw::<f64>(raw, column)?.trunc() as i64,
        AnyTypeInfoKind::Text => {
            let text = decode_raw::<String>(raw, column)?;
            text.trim()
                .parse::<i64>()
                .map_err(|_| decode_err(column, format!("not an integer: {text:?}")))?
        }
        other => {
            return Err(decode_err(
                column,
                format!("unexpected {} for an integer", other_name(other)),
            ));
        }
    };
    Ok(Some(value))
}

fn other_name(kind: AnyTypeInfoKind) -> &'static str {
    match kind {
        AnyTypeInfoKind::Null => "NULL",
        AnyTypeInfoKind::Bool => "BOOLEAN",
        AnyTypeInfoKind::SmallInt => "SMALLINT",
        AnyTypeInfoKind::Integer => "INTEGER",
        AnyTypeInfoKind::BigInt => "BIGINT",
        AnyTypeInfoKind::Real => "REAL",
        AnyTypeInfoKind::Double => "DOUBLE",
        AnyTypeInfoKind::Text => "TEXT",
        AnyTypeInfoKind::Blob => "BLOB",
    }
}

pub fn get_opt_i64(row: &AnyRow, column: &str) -> DbResult<Option<i64>> {
    opt_i64_from(row.try_get_raw(column)?, column)
}

pub fn get_opt_i64_at(row: &AnyRow, index: usize) -> DbResult<Option<i64>> {
    opt_i64_from(row.try_get_raw(index)?, &index.to_string())
}

pub fn get_i64(row: &AnyRow, column: &str) -> DbResult<i64> {
    get_opt_i64(row, column)?.ok_or_else(|| decode_err(column, "unexpected NULL"))
}

pub fn get_opt_bool(row: &AnyRow, column: &str) -> DbResult<Option<bool>> {
    Ok(get_opt_i64(row, column)?.map(|value| value != 0))
}

pub fn get_bool(row: &AnyRow, column: &str) -> DbResult<bool> {
    get_opt_bool(row, column)?.ok_or_else(|| decode_err(column, "unexpected NULL"))
}

fn opt_f64_from(raw: sqlx::any::AnyValueRef<'_>, column: &str) -> DbResult<Option<f64>> {
    if raw.is_null() {
        return Ok(None);
    }
    let value = match raw.type_info().kind() {
        AnyTypeInfoKind::Real => {
            let single = decode_raw::<f32>(raw, column)?;
            single.to_string().parse::<f64>().unwrap_or(f64::from(single))
        }
        AnyTypeInfoKind::Double => decode_raw::<f64>(raw, column)?,
        AnyTypeInfoKind::SmallInt | AnyTypeInfoKind::Integer | AnyTypeInfoKind::BigInt => {
            decode_raw::<i64>(raw, column)? as f64
        }
        AnyTypeInfoKind::Text => {
            let text = decode_raw::<String>(raw, column)?;
            text.trim()
                .parse::<f64>()
                .map_err(|_| decode_err(column, format!("not a number: {text:?}")))?
        }
        other => {
            return Err(decode_err(
                column,
                format!("unexpected {} for a float", other_name(other)),
            ));
        }
    };
    Ok(Some(value))
}

pub fn get_opt_f64(row: &AnyRow, column: &str) -> DbResult<Option<f64>> {
    opt_f64_from(row.try_get_raw(column)?, column)
}

pub fn get_opt_f64_at(row: &AnyRow, index: usize) -> DbResult<Option<f64>> {
    opt_f64_from(row.try_get_raw(index)?, &index.to_string())
}

pub fn get_f64(row: &AnyRow, column: &str) -> DbResult<f64> {
    get_opt_f64(row, column)?.ok_or_else(|| decode_err(column, "unexpected NULL"))
}

fn opt_string_from(raw: sqlx::any::AnyValueRef<'_>, column: &str) -> DbResult<Option<String>> {
    if raw.is_null() {
        return Ok(None);
    }
    let value = match raw.type_info().kind() {
        AnyTypeInfoKind::Text => decode_raw::<String>(raw, column)?,
        // MySQL `TEXT` columns are reported as blobs.
        AnyTypeInfoKind::Blob => {
            let bytes = decode_raw::<Vec<u8>>(raw, column)?;
            String::from_utf8(bytes).map_err(|err| decode_err(column, err.to_string()))?
        }
        AnyTypeInfoKind::SmallInt | AnyTypeInfoKind::Integer | AnyTypeInfoKind::BigInt => {
            decode_raw::<i64>(raw, column)?.to_string()
        }
        other => {
            return Err(decode_err(
                column,
                format!("unexpected {} for text", other_name(other)),
            ));
        }
    };
    Ok(Some(value))
}

pub fn get_opt_string(row: &AnyRow, column: &str) -> DbResult<Option<String>> {
    opt_string_from(row.try_get_raw(column)?, column)
}

pub fn get_opt_string_at(row: &AnyRow, index: usize) -> DbResult<Option<String>> {
    opt_string_from(row.try_get_raw(index)?, &index.to_string())
}

pub fn get_string(row: &AnyRow, column: &str) -> DbResult<String> {
    get_opt_string(row, column)?.ok_or_else(|| decode_err(column, "unexpected NULL"))
}

pub fn get_opt_json(row: &AnyRow, column: &str) -> DbResult<Option<Value>> {
    match get_opt_string(row, column)? {
        None => Ok(None),
        Some(text) => {
            let value: Value = serde_json::from_str(&text)
                .map_err(|err| decode_err(column, format!("invalid JSON: {err}")))?;
            Ok((!value.is_null()).then_some(value))
        }
    }
}

pub fn get_json(row: &AnyRow, column: &str) -> DbResult<Value> {
    Ok(get_opt_json(row, column)?.unwrap_or(Value::Null))
}

pub trait DbType: Sized {
    const NULLABLE: bool = false;

    fn decode(row: &AnyRow, column: &str) -> DbResult<Self>;
    fn to_sql(&self) -> SqlValue;
}

impl DbType for i64 {
    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_i64(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::Int(Some(*self))
    }
}

impl DbType for Option<i64> {
    const NULLABLE: bool = true;

    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_opt_i64(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::Int(*self)
    }
}

impl DbType for bool {
    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_bool(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::Bool(Some(*self))
    }
}

impl DbType for Option<bool> {
    const NULLABLE: bool = true;

    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_opt_bool(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::Bool(*self)
    }
}

impl DbType for f64 {
    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_f64(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::Float(Some(*self))
    }
}

impl DbType for Option<f64> {
    const NULLABLE: bool = true;

    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_opt_f64(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::Float(*self)
    }
}

impl DbType for String {
    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_string(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::Text(Some(self.clone()))
    }
}

impl DbType for Option<String> {
    const NULLABLE: bool = true;

    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_opt_string(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::Text(self.clone())
    }
}

impl DbType for Value {
    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_json(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::json(self)
    }
}

impl DbType for Option<Value> {
    const NULLABLE: bool = true;

    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        get_opt_json(row, column)
    }
    fn to_sql(&self) -> SqlValue {
        SqlValue::json_opt(self.as_ref())
    }
}

pub fn json_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

pub fn is_integrity_error(err: &sqlx::Error) -> bool {
    use sqlx::error::ErrorKind;
    match err {
        sqlx::Error::Database(db_err) => matches!(
            db_err.kind(),
            ErrorKind::UniqueViolation
                | ErrorKind::ForeignKeyViolation
                | ErrorKind::NotNullViolation
                | ErrorKind::CheckViolation
        ),
        _ => false,
    }
}
