use pgb_core::Db;
use pgb_core::time::now_secs;
use sqlx::AnyConnection;

use crate::db::{
    self, DbResult, Model, SqlValue, fetch_models, for_update, get_opt_i64, placeholders, quote,
};
use crate::models::{User, WalletLedgerEntry};

macro_rules! reasons {
    ($($name:ident = $value:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Reason { $($name),* }

        impl Reason {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$name => $value),* }
            }
        }
    };
}

reasons! {
    TopupCard = "topup_card",
    TopupCrypto = "topup_crypto",
    TopupGateway = "topup_gateway",
    TopupTonpays = "topup_tonpays",
    TopupStars = "topup_stars",
    Purchase = "purchase",
    Renew = "renew",
    ExtraVolume = "extra_volume",
    ExtraTime = "extra_time",
    ResellerPurchase = "reseller_purchase",
    ResellerAddon = "reseller_addon",
    ResellerBilling = "reseller_billing",
    ResellerRenew = "reseller_renew",
    Refund = "refund",
    Referral = "referral",
    GiftCode = "gift_code",
    GamePrize = "game_prize",
    AdminAdjust = "admin_adjust",
    AdminBulk = "admin_bulk",
}

const ADMIN_REASONS: [Reason; 2] = [Reason::AdminAdjust, Reason::AdminBulk];

#[derive(Debug, Clone)]
pub struct Change {
    pub reason: Reason,
    pub ref_type: Option<String>,
    pub ref_id: Option<String>,
    pub actor_id: Option<i64>,
}

impl Change {
    pub fn new(reason: Reason) -> Self {
        Self {
            reason,
            ref_type: None,
            ref_id: None,
            actor_id: None,
        }
    }

    pub fn about(mut self, ref_type: impl Into<String>, ref_id: impl ToString) -> Self {
        self.ref_type = Some(ref_type.into());
        self.ref_id = Some(ref_id.to_string());
        self
    }

    pub fn by(mut self, actor_id: i64) -> Self {
        self.actor_id = Some(actor_id);
        self
    }

    pub fn refund(&self) -> Self {
        Self {
            reason: Reason::Refund,
            ..self.clone()
        }
    }
}

fn clip(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

pub async fn lock_balance(db: &Db, conn: &mut AnyConnection, user_id: i64) -> DbResult<Option<i64>> {
    let sql = format!(
        "SELECT amount FROM {} WHERE id = ?{}",
        quote(db.dialect(), User::TABLE),
        for_update(db.dialect())
    );
    match sqlx::query(&db.sql(&sql))
        .bind(user_id)
        .fetch_optional(conn)
        .await?
    {
        Some(row) => Ok(Some(get_opt_i64(&row, "amount")?.unwrap_or(0))),
        None => Ok(None),
    }
}

/// Records a balance change that is already part of the caller's transaction.
pub async fn record(
    db: &Db,
    conn: &mut AnyConnection,
    user_id: i64,
    delta: i64,
    balance_after: i64,
    change: &Change,
) -> DbResult<()> {
    if delta == 0 {
        return Ok(());
    }
    let now = now_secs();
    let ref_id = change.ref_id.as_deref().map(|value| clip(value, 64));
    db::insert::<WalletLedgerEntry>(
        db,
        conn,
        vec![
            ("user_id", user_id.into()),
            ("delta", delta.into()),
            ("balance_after", balance_after.into()),
            ("reason", change.reason.as_str().into()),
            (
                "ref_type",
                change.ref_type.as_deref().map(|value| clip(value, 32)).into(),
            ),
            ("ref_id", ref_id.into()),
            ("actor_id", change.actor_id.into()),
            ("created_at", now.into()),
        ],
    )
    .await?;
    Ok(())
}

/// Sets a balance read with [`lock_balance`] in the same transaction and records the difference.
pub async fn set_balance(
    db: &Db,
    conn: &mut AnyConnection,
    user_id: i64,
    current: i64,
    balance: i64,
    change: &Change,
) -> DbResult<()> {
    if balance == current {
        return Ok(());
    }
    db::update::<User>(
        db,
        conn,
        vec![("amount", balance.into())],
        "WHERE id = ?",
        vec![user_id.into()],
    )
    .await?;
    record(db, conn, user_id, balance - current, balance, change).await
}

pub async fn shift(
    db: &Db,
    conn: &mut AnyConnection,
    user_id: i64,
    delta: i64,
    change: &Change,
) -> DbResult<Option<i64>> {
    let Some(current) = lock_balance(db, conn, user_id).await? else {
        return Ok(None);
    };
    let balance = current + delta;
    set_balance(db, conn, user_id, current, balance, change).await?;
    Ok(Some(balance))
}

/// Takes `amount` from a wallet; `None` when it does not cover it.
pub async fn debit(
    db: &Db,
    conn: &mut AnyConnection,
    user_id: i64,
    amount: i64,
    change: &Change,
) -> DbResult<Option<i64>> {
    let Some(current) = lock_balance(db, conn, user_id).await? else {
        return Ok(None);
    };
    if current < amount {
        return Ok(None);
    }
    set_balance(db, conn, user_id, current, current - amount, change).await?;
    Ok(Some(current - amount))
}

pub async fn record_bulk(
    db: &Db,
    conn: &mut AnyConnection,
    ids: Option<&[i64]>,
    delta: i64,
    change: &Change,
) -> DbResult<()> {
    if delta == 0 {
        return Ok(());
    }
    let actor = change
        .actor_id
        .map_or_else(|| "NULL".to_string(), |id| id.to_string());
    let mut sql = format!(
        "INSERT INTO wallet_ledger (user_id, delta, balance_after, reason, actor_id, created_at) \
         SELECT id, {delta}, amount, '{}', {actor}, {} FROM {}",
        change.reason.as_str(),
        now_secs(),
        quote(db.dialect(), User::TABLE)
    );
    let mut binds: Vec<SqlValue> = Vec::new();
    if let Some(ids) = ids {
        sql.push_str(&format!(" WHERE id IN ({})", placeholders(ids.len())));
        binds.extend(ids.iter().map(|id| SqlValue::from(*id)));
    }
    db::bind_all(sqlx::query(&db.sql(&sql)), binds)
        .execute(conn)
        .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerKind {
    All,
    In,
    Out,
    Admin,
}

impl LedgerKind {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("in") => Self::In,
            Some("out") => Self::Out,
            Some("admin") => Self::Admin,
            _ => Self::All,
        }
    }

    fn filter(self) -> String {
        match self {
            Self::All => String::new(),
            Self::In => " AND delta > 0".into(),
            Self::Out => " AND delta < 0".into(),
            Self::Admin => format!(
                " AND reason IN ({})",
                ADMIN_REASONS
                    .map(|reason| format!("'{}'", reason.as_str()))
                    .join(", ")
            ),
        }
    }
}

pub async fn list_for_user(
    db: &Db,
    user_id: i64,
    page: i64,
    limit: i64,
    kind: LedgerKind,
) -> DbResult<(Vec<WalletLedgerEntry>, i64)> {
    let filter = format!("WHERE user_id = ?{}", kind.filter());
    let mut conn = db.pool().acquire().await?;
    let total = db::fetch_int(
        db,
        &mut conn,
        &format!("SELECT COUNT(*) FROM wallet_ledger {filter}"),
        vec![user_id.into()],
    )
    .await?
    .unwrap_or(0);
    let rows = fetch_models::<WalletLedgerEntry>(
        db,
        &mut conn,
        &format!("{filter} ORDER BY id DESC LIMIT ? OFFSET ?"),
        vec![user_id.into(), limit.into(), ((page.max(1) - 1) * limit).into()],
    )
    .await?;
    Ok((rows, total))
}
