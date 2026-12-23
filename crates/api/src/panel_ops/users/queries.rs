use pgb_core::Dialect;
use pgb_core::time::now_secs;
use pgb_domain::db::{
    self, DbResult, Model, SqlValue, fetch_model, fetch_models, get_opt_i64_at, get_opt_string_at,
    placeholders, quote,
};
use pgb_domain::models::{Panels, Service, Transaction, User};
use pgb_services::Ctx;
use serde_json::{Map, Value, json};

const INACTIVE_STATUSES: [&str; 3] = ["ban", "BlockedBot", "DeleteAccount"];
const DAY: i64 = 86400;
const NEW_USER_WINDOW: i64 = DAY;
const NEW_USER_STATS_DAYS: usize = 7;

fn page_bounds(page: i64, per_page: i64) -> (i64, i64) {
    let page = page.max(1);
    ((page - 1) * per_page, per_page)
}

fn as_text(dialect: Dialect, column: &str) -> String {
    match dialect {
        Dialect::MySql => format!("CAST({column} AS CHAR)"),
    }
}

fn user_table(ctx: &Ctx) -> String {
    quote(ctx.app.db.dialect(), "user")
}

pub fn new_user_cutoff() -> i64 {
    now_secs() - NEW_USER_WINDOW
}

async fn count(ctx: &Ctx, sql: &str, binds: Vec<SqlValue>) -> DbResult<i64> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    Ok(db::fetch_int(db, &mut conn, sql, binds).await?.unwrap_or(0))
}

pub async fn list_users(
    ctx: &Ctx,
    q: &str,
    state: &str,
    page: i64,
    per_page: i64,
    sort: &str,
) -> DbResult<(Vec<User>, i64)> {
    let dialect = ctx.app.db.dialect();
    let (offset, limit) = page_bounds(page, per_page);
    let mut conditions: Vec<String> = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if !q.is_empty() {
        let like = format!("%{q}%");
        conditions.push(format!("({} LIKE ? OR number LIKE ?)", as_text(dialect, "id")));
        binds.push(like.clone().into());
        binds.push(like.into());
    }
    match state {
        "new" => {
            conditions.push("time_s >= ?".into());
            binds.push(new_user_cutoff().into());
        }
        "active" => {
            conditions.push(format!("(status IS NULL OR status NOT IN ({}))", placeholders(3)));
            binds.extend(INACTIVE_STATUSES.iter().map(|s| SqlValue::from(*s)));
        }
        "banned" | "blocked_bot" | "deleted" => {
            let status = match state {
                "banned" => "ban",
                "blocked_bot" => "BlockedBot",
                _ => "DeleteAccount",
            };
            conditions.push("status = ?".into());
            binds.push(status.into());
        }
        _ => {}
    }
    let filter = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    let total = count(
        ctx,
        &format!("SELECT COUNT(*) FROM {} {filter}", user_table(ctx)),
        binds.clone(),
    )
    .await?;
    let order = if sort == "oldest" { "ASC" } else { "DESC" };
    binds.push(limit.into());
    binds.push(offset.into());
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    let rows = fetch_models::<User>(
        db,
        &mut conn,
        &format!("{filter} ORDER BY time_s {order}, id DESC LIMIT ? OFFSET ?"),
        binds,
    )
    .await?;
    Ok((rows, total))
}

pub async fn count_new_users(ctx: &Ctx) -> DbResult<i64> {
    count(
        ctx,
        &format!("SELECT COUNT(*) FROM {} WHERE time_s >= ?", user_table(ctx)),
        vec![new_user_cutoff().into()],
    )
    .await
}

pub struct NewUserStats {
    pub new_24h: i64,
    pub new_prev_24h: i64,
    pub new_7d: i64,
    pub new_daily: Vec<i64>,
    pub new_buyers_24h: i64,
    pub active: i64,
    pub total: i64,
}

pub async fn new_user_stats(ctx: &Ctx) -> DbResult<NewUserStats> {
    let now = now_secs();
    let starts: Vec<i64> = (0..NEW_USER_STATS_DAYS)
        .map(|index| now - (NEW_USER_STATS_DAYS - index) as i64 * NEW_USER_WINDOW)
        .collect();
    let first = starts[0];
    let db = &ctx.app.db;
    let sql = db
        .sql(&format!(
            "SELECT time_s FROM {} WHERE time_s >= ?",
            user_table(ctx)
        ))
        .into_owned();
    let rows = sqlx::query(&sql).bind(first).fetch_all(db.pool()).await?;
    let mut daily = vec![0i64; NEW_USER_STATS_DAYS];
    for row in &rows {
        if let Some(time_s) = get_opt_i64_at(row, 0)? {
            let index = ((time_s - first).div_euclid(NEW_USER_WINDOW) as usize).min(NEW_USER_STATS_DAYS - 1);
            daily[index] += 1;
        }
    }
    let buyers = count(
        ctx,
        &format!(
            "SELECT COUNT(DISTINCT u.id) FROM {} u JOIN services s ON s.id = u.id \
             WHERE u.time_s >= ? AND (s.is_test IS NULL OR s.is_test = ?)",
            user_table(ctx)
        ),
        vec![(now - NEW_USER_WINDOW).into(), false.into()],
    )
    .await?;
    let active = count(
        ctx,
        &format!(
            "SELECT COUNT(*) FROM {} WHERE status IS NULL OR status NOT IN ({})",
            user_table(ctx),
            placeholders(3)
        ),
        INACTIVE_STATUSES.iter().map(|s| SqlValue::from(*s)).collect(),
    )
    .await?;
    let total = count(ctx, &format!("SELECT COUNT(*) FROM {}", user_table(ctx)), vec![]).await?;
    Ok(NewUserStats {
        new_24h: daily[NEW_USER_STATS_DAYS - 1],
        new_prev_24h: daily[NEW_USER_STATS_DAYS - 2],
        new_7d: daily.iter().sum(),
        new_daily: daily,
        new_buyers_24h: buyers,
        active,
        total,
    })
}

pub async fn get_user(ctx: &Ctx, user_id: i64) -> DbResult<Option<User>> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    fetch_model::<User>(db, &mut conn, "WHERE id = ?", vec![user_id.into()]).await
}

pub async fn user_services(ctx: &Ctx, user_id: i64) -> DbResult<Vec<Service>> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    fetch_models::<Service>(
        db,
        &mut conn,
        "WHERE id = ? ORDER BY createtime DESC",
        vec![user_id.into()],
    )
    .await
}

pub async fn user_referrals(ctx: &Ctx, user_id: i64) -> DbResult<i64> {
    let sql = format!(
        "SELECT COUNT(*) FROM {} WHERE {} = ?",
        user_table(ctx),
        quote(ctx.app.db.dialect(), "ref")
    );
    count(ctx, &sql, vec![user_id.into()]).await
}

pub async fn list_services(
    ctx: &Ctx,
    q: &str,
    panel: &str,
    state: &str,
    page: i64,
    per_page: i64,
) -> DbResult<(Vec<Service>, i64)> {
    let dialect = ctx.app.db.dialect();
    let (offset, limit) = page_bounds(page, per_page);
    let now = now_secs();
    let mut conditions: Vec<String> = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if !q.is_empty() {
        let like = format!("%{q}%");
        conditions.push(format!("(username LIKE ? OR {} LIKE ?)", as_text(dialect, "id")));
        binds.push(like.clone().into());
        binds.push(like.into());
    }
    if !panel.is_empty()
        && panel.chars().all(|c| c.is_ascii_digit())
        && let Ok(code) = panel.parse::<i64>()
    {
        conditions.push("in_panel = ?".into());
        binds.push(code.into());
    }
    match state {
        "active" => {
            conditions.push("enable = ?".into());
            binds.push(true.into());
            conditions.push("(expiration_time IS NULL OR expiration_time > ?)".into());
            binds.push(now.into());
        }
        "expired" => {
            conditions.push("(enable = ? OR expiration_time <= ?)".into());
            binds.push(false.into());
            binds.push(now.into());
        }
        "test" => {
            conditions.push("is_test = ?".into());
            binds.push(true.into());
        }
        _ => {}
    }
    let filter = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    let total = count(
        ctx,
        &format!("SELECT COUNT(*) FROM services {filter}"),
        binds.clone(),
    )
    .await?;
    binds.push(limit.into());
    binds.push(offset.into());
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    let rows = fetch_models::<Service>(
        db,
        &mut conn,
        &format!("{filter} ORDER BY createtime DESC, code DESC LIMIT ? OFFSET ?"),
        binds,
    )
    .await?;
    Ok((rows, total))
}

pub async fn list_panels(ctx: &Ctx) -> DbResult<Vec<Panels>> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    fetch_models::<Panels>(db, &mut conn, "ORDER BY code", vec![]).await
}

pub async fn get_panel(ctx: &Ctx, code: i64) -> DbResult<Option<Panels>> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    fetch_model::<Panels>(db, &mut conn, "WHERE code = ?", vec![code.into()]).await
}

pub async fn panel_names(ctx: &Ctx) -> DbResult<Vec<(i64, String)>> {
    let db = &ctx.app.db;
    let rows = sqlx::query("SELECT code, name FROM panels")
        .fetch_all(db.pool())
        .await?;
    let mut names: Vec<(i64, String)> = Vec::with_capacity(rows.len());
    for row in &rows {
        let code = get_opt_i64_at(row, 0)?.unwrap_or(0);
        let name = get_opt_string_at(row, 1)?.unwrap_or_else(|| "None".into());
        match names.iter_mut().find(|(existing, _)| *existing == code) {
            Some(entry) => entry.1 = name,
            None => names.push((code, name)),
        }
    }
    Ok(names)
}

pub fn panel_name(names: &[(i64, String)], code: i64) -> Option<String> {
    names
        .iter()
        .find(|(existing, _)| *existing == code)
        .map(|(_, name)| name.clone())
}

pub async fn list_panel_options(
    ctx: &Ctx,
    fields: &[String],
    q: &str,
    page: i64,
    per_page: i64,
) -> DbResult<(Vec<Map<String, Value>>, i64)> {
    let (offset, limit) = page_bounds(page, per_page);
    let db = &ctx.app.db;
    let dialect = db.dialect();
    let mut filter = String::new();
    let mut binds: Vec<SqlValue> = Vec::new();
    if !q.is_empty() {
        let like = format!("%{q}%");
        filter = "WHERE (name LIKE ? OR base_url LIKE ?)".into();
        binds.push(like.clone().into());
        binds.push(like.into());
    }
    let total = count(
        ctx,
        &format!("SELECT COUNT(*) FROM panels {filter}"),
        binds.clone(),
    )
    .await?;
    // Raw booleans cannot be read from MySQL and SQLite, so columns go through `select_expr`.
    let columns: Vec<String> = fields
        .iter()
        .filter_map(|field| Panels::COLUMNS.iter().find(|column| column.name == field))
        .map(|column| db::select_expr(dialect, None, column))
        .collect();
    binds.push(limit.into());
    binds.push(offset.into());
    let sql = db
        .sql(&format!(
            "SELECT {} FROM panels {filter} ORDER BY code LIMIT ? OFFSET ?",
            columns.join(", ")
        ))
        .into_owned();
    let rows = db::bind_all(sqlx::query(&sql), binds)
        .fetch_all(db.pool())
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut map = Map::new();
        for (index, field) in fields.iter().enumerate() {
            let value = match field.as_str() {
                "code" => get_opt_i64_at(row, index)?.map_or(Value::Null, |v| json!(v)),
                "enable" => get_opt_i64_at(row, index)?.map_or(Value::Null, |v| json!(v != 0)),
                _ => get_opt_string_at(row, index)?.map_or(Value::Null, Value::String),
            };
            map.insert(field.clone(), value);
        }
        out.push(map);
    }
    Ok((out, total))
}

pub async fn user_transactions(ctx: &Ctx, user_id: i64, limit: i64) -> DbResult<Vec<Transaction>> {
    let db = &ctx.app.db;
    let mut conn = db.pool().acquire().await?;
    fetch_models::<Transaction>(
        db,
        &mut conn,
        "WHERE user_id = ? ORDER BY id DESC LIMIT ?",
        vec![user_id.into(), limit.into()],
    )
    .await
}
