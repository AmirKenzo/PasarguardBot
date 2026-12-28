use pgb_core::i18n::{fa, fa_with};
use std::collections::{HashMap, HashSet};

use pgb_core::Db;
use pgb_core::db::Dialect;
use pgb_core::time::now_secs;
use sqlx::AnyConnection;

use crate::db::{
    self, DbResult, Model, SqlValue, fetch_model, fetch_models, get_opt_i64, get_opt_i64_at, get_opt_string,
    int_aggregate, placeholders, quote,
};
use crate::models::{Panels, Service};

pub const BULK_UPDATE_CHUNK_SIZE: usize = 1000;

pub trait IntArg {
    fn as_int(&self) -> Option<i64>;
}

impl IntArg for i64 {
    fn as_int(&self) -> Option<i64> {
        Some(*self)
    }
}

impl IntArg for Option<i64> {
    fn as_int(&self) -> Option<i64> {
        *self
    }
}

impl IntArg for &str {
    fn as_int(&self) -> Option<i64> {
        py_int_str(self.trim())
    }
}

impl IntArg for String {
    fn as_int(&self) -> Option<i64> {
        py_int_str(self.trim())
    }
}

fn unicode_digit(ch: char) -> Option<u32> {
    match ch {
        '0'..='9' => ch.to_digit(10),
        '\u{0660}'..='\u{0669}' => Some(ch as u32 - 0x0660),
        '\u{06F0}'..='\u{06F9}' => Some(ch as u32 - 0x06F0),
        _ => None,
    }
}

pub fn py_int_str(text: &str) -> Option<i64> {
    let text = text.trim();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') {
        return None;
    }
    let mut value: i64 = 0;
    let mut prev_underscore = false;
    for ch in digits.chars() {
        if ch == '_' {
            if prev_underscore {
                return None;
            }
            prev_underscore = true;
            continue;
        }
        prev_underscore = false;
        let digit = unicode_digit(ch)?;
        value = value.checked_mul(10)?.checked_add(i64::from(digit))?;
    }
    Some(if negative { -value } else { value })
}

pub(crate) fn py_isdigit(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| unicode_digit(ch).is_some())
}

pub(crate) fn py_strip(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

fn insert_defaults() -> Vec<(&'static str, SqlValue)> {
    vec![
        ("enable", false.into()),
        ("warning", 0i64.into()),
        ("low_volume_notified", false.into()),
        ("expire_notified", false.into()),
        ("data_limit_reset_strategy", "no_reset".into()),
        ("ip_limit", 0i64.into()),
        ("is_test", SqlValue::Bool(None)),
    ]
}

fn in_list(column: &str, count: usize) -> String {
    format!("{column} IN ({})", placeholders(count))
}

fn int_binds(values: &[i64]) -> Vec<SqlValue> {
    values.iter().map(|value| SqlValue::from(*value)).collect()
}

fn clean_usernames(usernames: &[&str]) -> Vec<String> {
    usernames
        .iter()
        .map(|name| py_strip(name))
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn dedupe_codes<C: IntArg>(codes: &[C]) -> Vec<i64> {
    let mut seen = HashSet::new();
    codes
        .iter()
        .filter_map(IntArg::as_int)
        .filter(|code| seen.insert(*code))
        .collect()
}

pub async fn insert_service(
    db: &Db,
    conn: &mut AnyConnection,
    values: Vec<(&str, SqlValue)>,
) -> DbResult<()> {
    if let Some((key, _)) = values.iter().find(|(key, _)| Service::column_kind(key).is_none()) {
        return Err(sqlx::Error::ColumnNotFound(key.to_string()));
    }
    let mut row = values;
    for (name, value) in insert_defaults() {
        if !row.iter().any(|(existing, _)| *existing == name) {
            row.push((name, value));
        }
    }
    db::insert::<Service>(db, conn, row).await.map(drop)
}

pub async fn create_service(db: &Db, values: Vec<(&str, SqlValue)>) -> DbResult<(bool, String)> {
    let result = async {
        let mut tx = db.pool().begin().await?;
        insert_service(db, &mut tx, values).await?;
        tx.commit().await
    }
    .await;
    Ok(match result {
        Ok(()) => (true, "Service created successfully.".to_string()),
        Err(err @ sqlx::Error::ColumnNotFound(_)) => return Err(err),
        Err(err) => (false, format!("Error in creating service: {err}")),
    })
}

pub enum ServiceLookup {
    Found(Box<Service>),
    Missing(String),
}

pub async fn get_service(db: &Db, code: impl IntArg) -> ServiceLookup {
    let Some(code) = code.as_int() else {
        return ServiceLookup::Missing("Service not found.".into());
    };
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<Service>(db, &mut conn, "WHERE code = ?", vec![code.into()]).await
    }
    .await;
    match result {
        Ok(Some(service)) => ServiceLookup::Found(Box::new(service)),
        Ok(None) => ServiceLookup::Missing("Service not found.".into()),
        Err(err) => ServiceLookup::Missing(format!("Error in getting service: {err}")),
    }
}

pub async fn find_by_panel_user(
    db: &Db,
    panel_code: i64,
    panel_userid: i64,
    username: &str,
    user_id: i64,
) -> DbResult<Option<Service>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<Service>(
        db,
        &mut conn,
        "WHERE in_panel = ? AND username = ? AND panel_userid = ? AND id = ?",
        vec![
            panel_code.into(),
            username.into(),
            panel_userid.into(),
            user_id.into(),
        ],
    )
    .await
}

pub async fn config_exists(
    db: &Db,
    conn: &mut AnyConnection,
    panel_code: i64,
    panel_userid: i64,
    username: &str,
) -> DbResult<bool> {
    let count = db::fetch_int(
        db,
        conn,
        "SELECT COUNT(*) FROM services WHERE in_panel = ? AND (panel_userid = ? OR username = ?)",
        vec![panel_code.into(), panel_userid.into(), username.into()],
    )
    .await?;
    Ok(count.unwrap_or(0) > 0)
}

pub async fn get_by_panel_userid(db: &Db, panel_code: i64, panel_userid: i64) -> DbResult<Option<Service>> {
    let mut conn = db.pool().acquire().await?;
    fetch_model::<Service>(
        db,
        &mut conn,
        "WHERE in_panel = ? AND panel_userid = ? ORDER BY code LIMIT 1",
        vec![panel_code.into(), panel_userid.into()],
    )
    .await
}

async fn models_or_log(db: &Db, tail: &str, binds: Vec<SqlValue>, message: &str) -> Vec<Service> {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_models::<Service>(db, &mut conn, tail, binds).await
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("{message}: {err}");
        Vec::new()
    })
}

pub async fn get_services_reverse(db: &Db, user_id: i64) -> Vec<Service> {
    models_or_log(
        db,
        "WHERE id = ? ORDER BY createtime DESC",
        vec![user_id.into()],
        "DB Error",
    )
    .await
}

pub async fn get_services_by_user_and_usernames(db: &Db, user_id: i64, usernames: &[&str]) -> Vec<Service> {
    let requested = clean_usernames(usernames);
    if requested.is_empty() {
        return Vec::new();
    }
    let tail = format!(
        "WHERE id = ? AND {} ORDER BY createtime DESC",
        in_list("username", requested.len())
    );
    let mut binds = vec![SqlValue::from(user_id)];
    binds.extend(requested.into_iter().map(SqlValue::from));
    models_or_log(db, &tail, binds, "DB Error get_services_by_user_and_usernames").await
}

pub async fn get_services_by_panel_and_usernames(
    db: &Db,
    panel_code: i64,
    usernames: &[&str],
) -> Vec<Service> {
    let requested = clean_usernames(usernames);
    if requested.is_empty() {
        return Vec::new();
    }
    let tail = format!("WHERE in_panel = ? AND {}", in_list("username", requested.len()));
    let mut binds = vec![SqlValue::from(panel_code)];
    binds.extend(requested.into_iter().map(SqlValue::from));
    models_or_log(db, &tail, binds, "DB Error get_services_by_panel_and_usernames").await
}

pub async fn get_services_by_usernames(db: &Db, usernames: &[&str]) -> Vec<Service> {
    let requested = clean_usernames(usernames);
    if requested.is_empty() {
        return Vec::new();
    }
    let tail = format!(
        "WHERE {} ORDER BY createtime DESC",
        in_list("username", requested.len())
    );
    let binds = requested.into_iter().map(SqlValue::from).collect();
    models_or_log(db, &tail, binds, "DB Error get_services_by_usernames").await
}

pub async fn update_service(db: &Db, code: impl IntArg, values: Vec<(&str, SqlValue)>) -> (bool, String) {
    let Some(code) = code.as_int() else {
        return (false, "Service not found.".into());
    };
    let result = async {
        let mut tx = db.pool().begin().await?;
        let exists = fetch_model::<Service>(db, &mut tx, "WHERE code = ?", vec![code.into()])
            .await?
            .is_some();
        if !exists {
            return Ok(false);
        }
        let set: Vec<_> = values
            .into_iter()
            .filter(|(key, _)| Service::column_kind(key).is_some())
            .collect();
        db::update::<Service>(db, &mut tx, set, "WHERE code = ?", vec![code.into()]).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    }
    .await;
    match result {
        Ok(true) => (true, "Service updated successfully.".into()),
        Ok(false) => (false, "Service not found.".into()),
        Err(err) => (false, format!("Error in updating service: {err}")),
    }
}

pub async fn transfer_service(db: &Db, code: impl IntArg, new_owner_id: i64) -> (bool, String) {
    update_service(db, code, vec![("id", new_owner_id.into())]).await
}

pub async fn bulk_update_services(db: &Db, updates: Vec<(i64, Vec<(&str, SqlValue)>)>) -> (usize, usize) {
    let mut codes = Vec::new();
    let mut fields_by_code: HashMap<i64, Vec<(&str, SqlValue)>> = HashMap::new();
    for (code, fields) in updates {
        if fields.is_empty() {
            continue;
        }
        codes.push(code);
        fields_by_code.insert(code, fields);
    }
    if codes.is_empty() {
        return (0, 0);
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let tail = format!("WHERE {}", in_list("code", codes.len()));
        let services = fetch_models::<Service>(db, &mut tx, &tail, int_binds(&codes)).await?;
        let mut updated = 0;
        for service in &services {
            let Some(fields) = fields_by_code.remove(&service.code) else {
                continue;
            };
            let set: Vec<_> = fields
                .into_iter()
                .filter(|(key, _)| Service::column_kind(key).is_some())
                .collect();
            if set.is_empty() {
                continue;
            }
            db::update::<Service>(db, &mut tx, set, "WHERE code = ?", vec![service.code.into()]).await?;
            updated += 1;
        }
        if updated > 0 {
            tx.commit().await?;
        }
        Ok::<_, sqlx::Error>((services.len(), updated))
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("DB Error bulk updating services: {err}");
        (0, 0)
    })
}

#[derive(Debug, thiserror::Error)]
#[error("Unknown Service columns: {0:?}")]
pub struct UnknownServiceColumns(pub Vec<String>);

pub async fn update_services_bulk<C: IntArg>(
    db: &Db,
    codes: &[C],
    values: Vec<(&str, SqlValue)>,
) -> Result<u64, UnknownServiceColumns> {
    if values.is_empty() {
        return Ok(0);
    }
    let unknown: Vec<String> = values
        .iter()
        .filter(|(key, _)| Service::column_kind(key).is_none())
        .map(|(key, _)| key.to_string())
        .collect();
    if !unknown.is_empty() {
        return Err(UnknownServiceColumns(unknown));
    }
    let codes = dedupe_codes(codes);
    if codes.is_empty() {
        return Ok(0);
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let mut matched = 0;
        for chunk in codes.chunks(BULK_UPDATE_CHUNK_SIZE) {
            let tail = format!("WHERE {}", in_list("code", chunk.len()));
            matched += db::update::<Service>(db, &mut tx, values.clone(), &tail, int_binds(chunk)).await?;
        }
        tx.commit().await?;
        Ok::<_, sqlx::Error>(matched)
    }
    .await;
    Ok(result.unwrap_or_else(|err| {
        tracing::error!("DB Error bulk updating services ({} codes): {err}", codes.len());
        0
    }))
}

pub async fn delete_service(db: &Db, code: impl IntArg) -> (bool, String) {
    let Some(code) = code.as_int() else {
        return (false, "Service not found.".into());
    };
    let result = async {
        let mut tx = db.pool().begin().await?;
        let deleted = db::delete::<Service>(db, &mut tx, "WHERE code = ?", vec![code.into()]).await?;
        if deleted == 0 {
            return Ok(false);
        }
        tx.commit().await?;
        Ok::<_, sqlx::Error>(true)
    }
    .await;
    match result {
        Ok(true) => (true, "Service deleted successfully.".into()),
        Ok(false) => (false, "Service not found.".into()),
        Err(err) => (false, format!("Error in deleting service: {err}")),
    }
}

pub async fn bulk_delete_services<C: IntArg>(db: &Db, codes: &[C]) -> u64 {
    let codes = dedupe_codes(codes);
    if codes.is_empty() {
        return 0;
    }
    let result = async {
        let mut tx = db.pool().begin().await?;
        let tail = format!("WHERE {}", in_list("code", codes.len()));
        let deleted = db::delete::<Service>(db, &mut tx, &tail, int_binds(&codes)).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(deleted)
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("DB Error bulk deleting services: {err}");
        0
    })
}

pub async fn get_unique_user_ids(db: &Db) -> Result<Vec<Option<i64>>, String> {
    let result = sqlx::query("SELECT DISTINCT id FROM services")
        .fetch_all(db.pool())
        .await;
    match result {
        Ok(rows) => rows
            .iter()
            .map(|row| get_opt_i64_at(row, 0))
            .collect::<DbResult<_>>()
            .map_err(|err| format!("Error in fetching unique user IDs: {err}")),
        Err(err) => Err(format!("Error in fetching unique user IDs: {err}")),
    }
}

pub async fn total_volume(db: &Db) -> i64 {
    let sql = format!(
        "SELECT {} FROM services",
        int_aggregate(db.dialect(), "SUM(package_size)")
    );
    let result = async {
        let mut conn = db.pool().acquire().await?;
        db::fetch_int(db, &mut conn, &sql, vec![]).await
    }
    .await;
    match result {
        Ok(total) => total.unwrap_or(0),
        Err(err) => {
            tracing::error!("Error getting total volume: {err}");
            0
        }
    }
}

const PAID: &str = "(services.is_test = FALSE OR services.is_test IS NULL)";

async fn grouped_counts(db: &Db, sql: &str, binds: Vec<SqlValue>) -> DbResult<Vec<(Option<i64>, i64)>> {
    let rows = db::bind_all(sqlx::query(&db.sql(sql)), binds)
        .fetch_all(db.pool())
        .await?;
    rows.iter()
        .map(|row| Ok((get_opt_i64_at(row, 0)?, get_opt_i64_at(row, 1)?.unwrap_or(0))))
        .collect()
}

pub async fn get_top_customers_by_config_count(db: &Db, limit: i64) -> Vec<(Option<i64>, i64)> {
    let sql = format!(
        "SELECT services.id, COUNT(*) AS cnt FROM services WHERE services.id IS NOT NULL AND {PAID} \
         GROUP BY services.id ORDER BY COUNT(*) DESC LIMIT ?"
    );
    grouped_counts(db, &sql, vec![limit.into()])
        .await
        .unwrap_or_else(|err| {
            tracing::error!("Error getting top customers by config: {err}");
            Vec::new()
        })
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct TodayConfigStats {
    pub total_today: i64,
    pub top_buyers: Vec<(Option<i64>, i64)>,
}

pub async fn get_today_config_stats(db: &Db, today_ts: i64, limit: i64) -> TodayConfigStats {
    let today = format!("{PAID} AND services.createtime IS NOT NULL AND services.createtime >= ?");
    let result = async {
        let mut conn = db.pool().acquire().await?;
        let total = db::fetch_int(
            db,
            &mut conn,
            &format!("SELECT COUNT(*) FROM services WHERE {today}"),
            vec![today_ts.into()],
        )
        .await?
        .unwrap_or(0);
        drop(conn);
        let top = grouped_counts(
            db,
            &format!(
                "SELECT services.id, COUNT(*) AS cnt FROM services WHERE {today} AND services.id IS NOT NULL \
                 GROUP BY services.id ORDER BY COUNT(*) DESC LIMIT ?"
            ),
            vec![today_ts.into(), limit.into()],
        )
        .await?;
        Ok::<_, sqlx::Error>(TodayConfigStats {
            total_today: total,
            top_buyers: top,
        })
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("Error getting today config stats: {err}");
        TodayConfigStats::default()
    })
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct PeriodStats {
    pub total: i64,
    pub active: i64,
    pub disabled: i64,
    pub test_total: i64,
    pub paid_total: i64,
    pub total_volume_bytes: i64,
    pub paid_period: i64,
    pub test_period: i64,
    pub expiring_3d: i64,
    pub expiring_7d: i64,
    pub expired: i64,
    pub top_panels: Vec<(String, i64)>,
    pub top_volumes: Vec<(String, i64)>,
}

fn panel_label(name: Option<String>, panel_id: i64) -> String {
    match name {
        Some(name) if !name.is_empty() => name,
        _ => fa_with("services.panel_number", &[("panel_id", &panel_id)]),
    }
}

fn volume_label(size_bytes: Option<i64>) -> String {
    let size = match size_bytes {
        Some(size) if size != 0 => size,
        _ => return fa("format.unknown").to_string(),
    };
    let gb = size as f64 / 1024f64.powi(3);
    if gb >= 1.0 {
        if gb == gb.trunc() {
            format!("{gb:.0} GB")
        } else {
            format!("{gb:.1} GB")
        }
    } else {
        format!("{:.0} MB", size as f64 / 1024f64.powi(2))
    }
}

pub async fn get_period_stats(db: &Db, start_ts: i64, end_ts: Option<i64>) -> PeriodStats {
    let result = period_stats(db, start_ts, end_ts).await;
    result.unwrap_or_else(|err| {
        tracing::error!("Error getting period service stats: {err}");
        PeriodStats::default()
    })
}

async fn period_stats(db: &Db, start_ts: i64, end_ts: Option<i64>) -> DbResult<PeriodStats> {
    let dialect = db.dialect();
    let now = now_secs();
    let exp_3d = now + 3 * 86400;
    let exp_7d = now + 7 * 86400;
    let sum = |cond: &str| int_aggregate(dialect, &format!("SUM(CASE WHEN {cond} THEN 1 ELSE 0 END)"));
    let test_cond = "services.is_test = TRUE";

    let mut period_binds: Vec<SqlValue> = Vec::new();
    let period = |extra: &str, binds: &mut Vec<SqlValue>| -> String {
        if start_ts <= 0 {
            return extra.to_string();
        }
        let mut cond = "services.createtime IS NOT NULL AND services.createtime >= ?".to_string();
        binds.push(start_ts.into());
        if let Some(end) = end_ts {
            cond.push_str(" AND services.createtime < ?");
            binds.push(end.into());
        }
        format!("{cond} AND {extra}")
    };
    let paid_period = sum(&period(PAID, &mut period_binds));
    let test_period = sum(&period(test_cond, &mut period_binds));
    let sql = format!(
        "SELECT COUNT(*), {active}, {disabled}, {test_total}, {paid_total}, {volume}, {paid_period}, {test_period}, \
         {exp3}, {exp7}, {expired} FROM services",
        active = sum("services.enable = TRUE"),
        disabled = sum("services.enable = FALSE"),
        test_total = sum(test_cond),
        paid_total = sum(PAID),
        volume = int_aggregate(dialect, "SUM(services.package_size)"),
        exp3 = sum(
            "services.expiration_time IS NOT NULL AND services.expiration_time > ? AND services.expiration_time <= ?"
        ),
        exp7 = sum(
            "services.expiration_time IS NOT NULL AND services.expiration_time > ? AND services.expiration_time <= ?"
        ),
        expired = sum("services.expiration_time IS NOT NULL AND services.expiration_time <= ?"),
    );
    let mut binds = period_binds;
    binds.extend([now, exp_3d, now, exp_7d, now].map(SqlValue::from));
    let row = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .fetch_one(db.pool())
        .await?;
    let at = |index| get_opt_i64_at(&row, index).map(|value| value.unwrap_or(0));
    let mut stats = PeriodStats {
        total: at(0)?,
        active: at(1)?,
        disabled: at(2)?,
        test_total: at(3)?,
        paid_total: at(4)?,
        total_volume_bytes: at(5)?,
        paid_period: at(6)?,
        test_period: at(7)?,
        expiring_3d: at(8)?,
        expiring_7d: at(9)?,
        expired: at(10)?,
        ..PeriodStats::default()
    };

    let mut range = String::new();
    let mut range_binds: Vec<SqlValue> = Vec::new();
    if start_ts > 0 {
        range.push_str(" AND services.createtime IS NOT NULL AND services.createtime >= ?");
        range_binds.push(start_ts.into());
        if let Some(end) = end_ts {
            range.push_str(" AND services.createtime < ?");
            range_binds.push(end.into());
        }
    }
    let panels_sql = format!(
        "SELECT panels.name, services.in_panel, COUNT(*) AS cnt FROM services \
         JOIN panels ON panels.code = services.in_panel \
         WHERE services.in_panel IS NOT NULL AND {PAID}{range} \
         GROUP BY panels.name, services.in_panel ORDER BY COUNT(*) DESC LIMIT 5"
    );
    let rows = db::bind_all(sqlx::query(&db.sql(&panels_sql)), range_binds.clone())
        .fetch_all(db.pool())
        .await?;
    for row in &rows {
        let name = get_opt_string(row, "name")?;
        let panel = get_opt_i64(row, "in_panel")?.unwrap_or(0);
        stats
            .top_panels
            .push((panel_label(name, panel), get_opt_i64(row, "cnt")?.unwrap_or(0)));
    }
    let volume_sql = format!(
        "SELECT services.package_size, COUNT(*) AS cnt FROM services \
         WHERE {PAID} AND services.package_size IS NOT NULL{range} \
         GROUP BY services.package_size ORDER BY COUNT(*) DESC LIMIT 5"
    );
    let rows = db::bind_all(sqlx::query(&db.sql(&volume_sql)), range_binds)
        .fetch_all(db.pool())
        .await?;
    for row in &rows {
        stats.top_volumes.push((
            volume_label(get_opt_i64(row, "package_size")?),
            get_opt_i64(row, "cnt")?.unwrap_or(0),
        ));
    }
    Ok(stats)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ServiceStats {
    pub service_count: i64,
    pub total_volume_bytes: i64,
    pub test_services_count: i64,
    pub paid_services_count: i64,
}

pub async fn get_stats(db: &Db) -> ServiceStats {
    let dialect = db.dialect();
    let sum = |cond: &str| int_aggregate(dialect, &format!("SUM(CASE WHEN {cond} THEN 1 ELSE 0 END)"));
    let sql = format!(
        "SELECT COUNT(*), {}, {}, {} FROM services",
        int_aggregate(dialect, "SUM(services.package_size)"),
        sum("services.is_test = TRUE"),
        sum(PAID)
    );
    let result = async {
        let row = sqlx::query(&sql).fetch_one(db.pool()).await?;
        let at = |index| get_opt_i64_at(&row, index).map(|value| value.unwrap_or(0));
        Ok::<_, sqlx::Error>(ServiceStats {
            service_count: at(0)?,
            total_volume_bytes: at(1)?,
            test_services_count: at(2)?,
            paid_services_count: at(3)?,
        })
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("Error getting service stats: {err}");
        ServiceStats::default()
    })
}

pub async fn has_active_service(db: &Db, user_id: i64) -> bool {
    let result = async {
        let mut conn = db.pool().acquire().await?;
        fetch_model::<Service>(
            db,
            &mut conn,
            "WHERE id = ? AND enable = ?",
            vec![user_id.into(), true.into()],
        )
        .await
    }
    .await;
    match result {
        Ok(service) => service.is_some(),
        Err(err) => {
            tracing::error!("DB Error: {err}");
            false
        }
    }
}

pub async fn get_panel_active_services(db: &Db, panel_code: i64) -> Vec<Service> {
    models_or_log(
        db,
        "WHERE in_panel = ? AND enable = ?",
        vec![panel_code.into(), true.into()],
        "DB Error getting panel services",
    )
    .await
}

async fn service_with_panel(db: &Db, condition: &str, value: String) -> DbResult<Option<(Service, Panels)>> {
    let dialect = db.dialect();
    let sql = format!(
        "SELECT {}, {} FROM services JOIN panels ON services.in_panel = panels.code WHERE {condition}",
        db::select_list::<Service>(dialect, Some("services")),
        panel_select_list(dialect)
    );
    let row = sqlx::query(&db.sql(&sql))
        .bind(value)
        .fetch_optional(db.pool())
        .await?;
    match row {
        Some(row) => Ok(Some((Service::from_row(&row)?, panel_from_prefixed(&row)?))),
        None => Ok(None),
    }
}

fn panel_select_list(dialect: Dialect) -> String {
    Panels::COLUMNS
        .iter()
        .map(|column| {
            let expr = db::select_expr(dialect, Some("panels"), column);
            let plain = quote(dialect, column.name);
            let alias = quote(dialect, &format!("p_{}", column.name));
            match expr.rfind(&format!(" AS {plain}")) {
                Some(pos) => format!("{} AS {alias}", &expr[..pos]),
                None => format!("{expr} AS {alias}"),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn panel_from_prefixed(row: &sqlx::any::AnyRow) -> DbResult<Panels> {
    use crate::db::{get_i64, get_json, get_opt_bool, get_string};
    Ok(Panels {
        code: get_i64(row, "p_code")?,
        name: get_string(row, "p_name")?,
        enable: get_opt_bool(row, "p_enable")?,
        base_url: get_string(row, "p_base_url")?,
        tunnel_url: get_opt_string(row, "p_tunnel_url")?,
        username: get_string(row, "p_username")?,
        password: get_string(row, "p_password")?,
        cookie: get_string(row, "p_cookie")?,
        auth_type: get_string(row, "p_auth_type")?,
        panel_type: get_string(row, "p_panel_type")?,
        button_settings: get_json(row, "p_button_settings")?,
        subscription_settings: get_json(row, "p_subscription_settings")?,
        test_settings: get_json(row, "p_test_settings")?,
        renewal_settings: get_json(row, "p_renewal_settings")?,
        feature_settings: get_json(row, "p_feature_settings")?,
    })
}

pub async fn get_service_and_panel_by_username(db: &Db, username: &str) -> Option<(Service, Panels)> {
    let result = async {
        if let Some(found) = service_with_panel(db, "services.username = ?", username.to_string()).await? {
            return Ok(Some(found));
        }
        service_with_panel(db, "lower(services.username) = ?", username.to_lowercase()).await
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("DB Error getting service+panel by username: {err}");
        None
    })
}

fn keyset_after(
    after_expiration_time: Option<i64>,
    after_code: Option<i64>,
    filters: &mut Vec<String>,
    binds: &mut Vec<SqlValue>,
) {
    if let (Some(exp), Some(code)) = (after_expiration_time, after_code) {
        filters.push(
            "(services.expiration_time > ? OR (services.expiration_time = ? AND services.code > ?))".into(),
        );
        binds.extend([exp, exp, code].map(SqlValue::from));
    }
}

async fn batch(
    db: &Db,
    filters: Vec<String>,
    mut binds: Vec<SqlValue>,
    order: &str,
    limit: i64,
    message: &str,
) -> Vec<Service> {
    binds.push(limit.into());
    let tail = format!("WHERE {} ORDER BY {order} LIMIT ?", filters.join(" AND "));
    models_or_log(db, &tail, binds, message).await
}

#[allow(clippy::too_many_arguments)]
pub async fn get_services_for_expiration_check_batch(
    db: &Db,
    panel_codes: &[i64],
    current_time: i64,
    expiring_time: i64,
    limit: i64,
    after_expiration_time: Option<i64>,
    after_code: Option<i64>,
) -> Vec<Service> {
    if panel_codes.is_empty() {
        return Vec::new();
    }
    let mut filters = vec![
        in_list("services.in_panel", panel_codes.len()),
        "services.expiration_time IS NOT NULL".into(),
        "services.expiration_time <= ?".into(),
        "((services.expiration_time > ? AND (services.expire_notified IS NULL OR services.expire_notified <> TRUE)) \
         OR (services.expiration_time <= ? AND (services.warning IS NULL OR services.warning = ?)))"
            .into(),
    ];
    let mut binds = int_binds(panel_codes);
    binds.extend([expiring_time, current_time, current_time, 0].map(SqlValue::from));
    keyset_after(after_expiration_time, after_code, &mut filters, &mut binds);
    batch(
        db,
        filters,
        binds,
        "services.expiration_time ASC, services.code ASC",
        limit,
        "DB Error getting services for expiration check",
    )
    .await
}

/// Trials whose time ran out and whose owner has not been told yet.
pub async fn get_ended_trials_without_notice(
    db: &Db,
    current_time: i64,
    limit: i64,
    after_code: i64,
) -> Vec<Service> {
    let filters = vec![
        "services.is_test = TRUE".into(),
        "services.expiration_time IS NOT NULL".into(),
        "services.expiration_time <= ?".into(),
        "(services.warning IS NULL OR services.warning = 0)".into(),
        "services.code > ?".into(),
    ];
    batch(
        db,
        filters,
        vec![current_time.into(), after_code.into()],
        "services.code ASC",
        limit,
        "DB Error getting ended trials",
    )
    .await
}

/// Marks a service as told that it ended. True for one caller only, so the message goes out once.
pub async fn claim_ended_notice(db: &Db, code: i64, now: i64) -> DbResult<bool> {
    let sql = "UPDATE services SET warning = 1, warning_time = ? \
               WHERE code = ? AND (warning IS NULL OR warning = 0)";
    let result = sqlx::query(&db.sql(sql))
        .bind(now)
        .bind(code)
        .execute(db.pool())
        .await?;
    Ok(result.rows_affected() == 1)
}

#[allow(clippy::too_many_arguments)]
pub async fn get_services_expired_grace_period_batch(
    db: &Db,
    panel_codes: &[i64],
    current_time: i64,
    limit: i64,
    after_expiration_time: Option<i64>,
    after_code: Option<i64>,
    grace_seconds: i64,
) -> Vec<Service> {
    if panel_codes.is_empty() {
        return Vec::new();
    }
    let mut filters = vec![
        in_list("services.in_panel", panel_codes.len()),
        "services.expiration_time IS NOT NULL".into(),
        "services.expiration_time <= ?".into(),
    ];
    let mut binds = int_binds(panel_codes);
    binds.push((current_time - grace_seconds).into());
    keyset_after(after_expiration_time, after_code, &mut filters, &mut binds);
    batch(
        db,
        filters,
        binds,
        "services.expiration_time ASC, services.code ASC",
        limit,
        "DB Error getting services expired grace period",
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ServiceVolumeRow {
    pub code: i64,
    pub username: String,
    pub id: Option<i64>,
    pub is_test: Option<bool>,
    pub expiration_time: Option<i64>,
    pub panel_userid: Option<i64>,
    pub warning: i64,
    pub low_volume_notified: bool,
    pub in_panel: Option<i64>,
}

pub async fn get_all_services_by_panels_batch(
    db: &Db,
    panel_codes: &[i64],
    limit: i64,
    after_code: Option<i64>,
) -> Vec<ServiceVolumeRow> {
    let dialect = db.dialect();
    let wanted = [
        "code",
        "username",
        "id",
        "is_test",
        "expiration_time",
        "panel_userid",
        "warning",
        "low_volume_notified",
        "in_panel",
    ];
    let cols: Vec<String> = Service::COLUMNS
        .iter()
        .filter(|column| wanted.contains(&column.name))
        .map(|column| db::select_expr(dialect, None, column))
        .collect();
    if panel_codes.is_empty() {
        return Vec::new();
    }
    let mut filters = vec![in_list("services.in_panel", panel_codes.len())];
    let mut binds = int_binds(panel_codes);
    if let Some(code) = after_code {
        filters.push("services.code > ?".into());
        binds.push(code.into());
    }
    binds.push(limit.into());
    let sql = format!(
        "SELECT {} FROM services WHERE {} ORDER BY services.code ASC LIMIT ?",
        cols.join(", "),
        filters.join(" AND ")
    );
    let result = async {
        let rows = db::bind_all(sqlx::query(&db.sql(&sql)), binds)
            .fetch_all(db.pool())
            .await?;
        rows.iter()
            .map(|row| {
                Ok(ServiceVolumeRow {
                    code: db::get_i64(row, "code")?,
                    username: db::get_string(row, "username")?,
                    id: get_opt_i64(row, "id")?,
                    is_test: db::get_opt_bool(row, "is_test")?,
                    expiration_time: get_opt_i64(row, "expiration_time")?,
                    panel_userid: get_opt_i64(row, "panel_userid")?,
                    warning: db::get_i64(row, "warning")?,
                    low_volume_notified: db::get_bool(row, "low_volume_notified")?,
                    in_panel: get_opt_i64(row, "in_panel")?,
                })
            })
            .collect::<DbResult<Vec<_>>>()
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("DB Error getting services by panels: {err}");
        Vec::new()
    })
}

fn ilike(column: &str) -> String {
    format!("lower({column}) LIKE lower(?) ESCAPE '/'")
}

fn escape_like(term: &str) -> String {
    term.replace('/', "//").replace('%', "/%").replace('_', "/_")
}

fn inline_search_filter(q: &str) -> Option<(String, Vec<SqlValue>)> {
    let term = py_strip(q);
    if term.is_empty() {
        return None;
    }
    let pattern = format!("{}%", escape_like(term));
    if py_isdigit(term) {
        return Some((
            format!(
                "(CAST(services.code AS CHAR) LIKE ? OR {})",
                ilike("services.username")
            ),
            vec![pattern.clone().into(), pattern.into()],
        ));
    }
    Some((ilike("services.username"), vec![pattern.into()]))
}

async fn paginate_services(
    db: &Db,
    filters: Vec<String>,
    binds: Vec<SqlValue>,
    page: i64,
    limit: i64,
) -> (Vec<Service>, i64) {
    let page = page.max(1);
    let limit = limit.clamp(1, 50);
    let offset = (page - 1) * limit;
    let where_sql = if filters.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", filters.join(" AND "))
    };
    let result = async {
        let mut conn = db.pool().acquire().await?;
        let total = db::fetch_int(
            db,
            &mut conn,
            &format!("SELECT COUNT(*) FROM services {where_sql}"),
            binds.clone(),
        )
        .await?
        .unwrap_or(0);
        let mut page_binds = binds;
        page_binds.extend([limit, offset].map(SqlValue::from));
        let tail =
            format!("{where_sql} ORDER BY services.createtime DESC, services.code DESC LIMIT ? OFFSET ?");
        let rows = fetch_models::<Service>(db, &mut conn, tail.trim_start(), page_binds).await?;
        Ok::<_, sqlx::Error>((rows, total))
    }
    .await;
    result.unwrap_or_else(|err| {
        tracing::error!("Error in service pagination: {err}");
        (Vec::new(), 0)
    })
}

fn owner_filters(
    user_id: i64,
    search: Option<&str>,
    panel_code: Option<i64>,
) -> (Vec<String>, Vec<SqlValue>) {
    let mut filters = vec!["services.id = ?".to_string()];
    let mut binds = vec![SqlValue::from(user_id)];
    if let Some(panel) = panel_code {
        filters.push("services.in_panel = ?".into());
        binds.push(panel.into());
    }
    if let Some((filter, values)) = search.filter(|s| !s.is_empty()).and_then(inline_search_filter) {
        filters.push(filter);
        binds.extend(values);
    }
    (filters, binds)
}

pub async fn get_user_services_paginated(
    db: &Db,
    user_id: i64,
    page: i64,
    limit: i64,
    search: Option<&str>,
    panel_code: Option<i64>,
) -> (Vec<Service>, i64) {
    let (filters, binds) = owner_filters(user_id, search, panel_code);
    paginate_services(db, filters, binds, page, limit).await
}

pub async fn get_user_service_panel_counts(db: &Db, user_id: i64) -> Vec<(i64, i64)> {
    let sql = "SELECT services.in_panel, COUNT(*) FROM services \
               WHERE services.id = ? AND services.in_panel IS NOT NULL GROUP BY services.in_panel";
    match grouped_counts(db, sql, vec![user_id.into()]).await {
        Ok(rows) => rows
            .into_iter()
            .map(|(panel, count)| (panel.unwrap_or(0), count))
            .collect(),
        Err(err) => {
            tracing::error!("Error grouping services by panel: {err}");
            Vec::new()
        }
    }
}
