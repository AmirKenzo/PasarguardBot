pub mod config_links;
pub mod locations;
pub mod panel_settings;
pub mod purchase;
pub mod usage_chart;
pub mod usernames;

use std::future::Future;

use pgb_domain::repo::wallet_ledger::Change;
use pgb_domain::repo::{discount_codes, user as user_repo};

use crate::Ctx;
use crate::billing::refund::give_back;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct UserError(pub String);

pub fn user_error(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(UserError(message.into()))
}

pub fn user_message(err: &anyhow::Error) -> Option<String> {
    err.downcast_ref::<UserError>().map(|err| err.0.clone())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricePreview {
    pub base_price: i64,
    pub final_price: i64,
    pub discount_percent: i64,
    pub discount_code: Option<String>,
}

pub async fn calculate_price(
    ctx: &Ctx,
    user_id: i64,
    base_price: i64,
    discount_code: Option<&str>,
) -> anyhow::Result<PricePreview> {
    let code = discount_code.unwrap_or("").trim();
    if code.is_empty() {
        return Ok(PricePreview {
            base_price,
            final_price: base_price,
            discount_percent: 0,
            discount_code: None,
        });
    }
    let discount = discount_codes::validate_discount_code(&ctx.app.db, code, Some(user_id))
        .await
        .map_err(user_error)?;
    let percent = discount.discount_percentage;
    Ok(PricePreview {
        base_price,
        final_price: (base_price - base_price * percent / 100).max(0),
        discount_percent: percent,
        discount_code: Some(code.to_string()),
    })
}

pub struct ChargeFailure {
    pub error: anyhow::Error,
    pub refunded: bool,
}

pub async fn charge_then_apply<T, F, Fut>(
    ctx: &Ctx,
    user_id: i64,
    price: i64,
    change: Change,
    apply: F,
) -> anyhow::Result<Option<(T, i64)>>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = anyhow::Result<T>>,
{
    charge_then_apply_checked(ctx, user_id, price, change, apply)
        .await
        .map_err(|failure| failure.error)
}

pub async fn charge_then_apply_checked<T, F, Fut>(
    ctx: &Ctx,
    user_id: i64,
    price: i64,
    change: Change,
    apply: F,
) -> Result<Option<(T, i64)>, ChargeFailure>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = anyhow::Result<T>>,
{
    let db = &ctx.app.db;
    let debited = user_repo::debit_money_if_sufficient(db, user_id, price, &change)
        .await
        .map_err(|err| ChargeFailure {
            error: err.into(),
            refunded: false,
        })?;
    let Some(new_balance) = debited else {
        return Ok(None);
    };
    match apply().await {
        Ok(result) => Ok(Some((result, new_balance))),
        Err(error) => {
            let balance = give_back(ctx, user_id, price, &change, None).await;
            let refunded = balance.is_some();
            tracing::warn!(
                "Paid change failed, refunded user={user_id} price={price} service={:?} balance={balance:?}",
                change.ref_id
            );
            Err(ChargeFailure { error, refunded })
        }
    }
}
