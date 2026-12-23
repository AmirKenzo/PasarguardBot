use std::collections::HashSet;

use grammers_tl_types as tl;
use pgb_core::i18n::{fa, fa_with};
use pgb_domain::models::{Settings, StarsTransaction};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::cryptopayments::amount_micros;
use pgb_domain::repo::{auto_card, settings as settings_repo, stars_transactions};
use pgb_telegram::ParseMode;
use rand::Rng;

use crate::Ctx;

pub const AUTO_CARD_TTL_SECONDS: i64 = 1800;
pub const STAR_USD_PRICE: f64 = 0.015;

const DUST_ATTEMPTS: usize = 20;
const MATCH_TOLERANCE_MICROS: i128 = 1;
const CRYPTO_TAX_PERCENT: f64 = 9.0;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct TopupError(pub String);

pub fn manual_card_available(settings: &Settings, safe: bool) -> bool {
    settings.flag("pay_mode")
        && (safe || settings.get_str("manual_card_visibility").as_deref() != Some("safe_mode"))
}

pub fn auto_card_available(settings: &Settings, safe: bool) -> bool {
    if !settings.flag("auto_cart") {
        return false;
    }
    safe || settings.get_str("auto_card_visibility").as_deref() == Some("all")
}

pub fn to_auto_card_rial(amount: i64) -> i64 {
    let rial = (amount * 10).to_string();
    let mut rng = rand::rng();
    let keep = rial.len().saturating_sub(3);
    let random_len = if rial.len() <= 3 { rial.len() } else { 3 };
    let prefix = if rial.len() <= 3 { "" } else { &rial[..keep] };
    let mut digits = prefix.to_string();
    for _ in 0..random_len {
        digits.push(char::from(b'0' + rng.random_range(0..=9u8)));
    }
    digits.parse().unwrap_or(0)
}

pub struct AutoCardInvoice {
    pub order_id: i64,
    pub amount_rial: i64,
    pub created_at: i64,
}

pub async fn create_auto_card_invoice(
    ctx: &Ctx,
    user_id: i64,
    amount: i64,
) -> anyhow::Result<Option<AutoCardInvoice>> {
    let db = &ctx.app.db;
    let mut order_id = rand::rng().random_range(auto_card::CODE_MIN..=auto_card::CODE_MAX);
    for _ in 0..10 {
        if auto_card::read(db, order_id).await?.is_none() {
            break;
        }
        order_id = rand::rng().random_range(auto_card::CODE_MIN..=auto_card::CODE_MAX);
    }
    let mut amount_rial = to_auto_card_rial(amount);
    for _ in 0..10 {
        if !auto_card::exists_by_amount(db, amount_rial).await? {
            break;
        }
        amount_rial = to_auto_card_rial(amount);
    }
    let created_at = pgb_core::time::now_secs();
    let created = auto_card::create(
        db,
        order_id,
        created_at,
        amount_rial,
        amount,
        user_id,
        false,
        None,
    )
    .await;
    Ok(created.map(|_| AutoCardInvoice {
        order_id,
        amount_rial,
        created_at,
    }))
}

fn norm6_micros(value: f64) -> Option<i128> {
    amount_micros(&format!("{:.6}", round6(value)))
}

fn round6(value: f64) -> f64 {
    let text = format!("{value:.6}");
    text.parse().unwrap_or(value)
}

pub fn crypto_amount_with_tax(
    price: i64,
    amount_toman: i64,
    reserved: &HashSet<String>,
) -> anyhow::Result<f64> {
    if price <= 0 {
        anyhow::bail!("division by zero");
    }
    let mut blocked: HashSet<i128> = HashSet::new();
    for value in reserved {
        if let Some(micros) = amount_micros(value) {
            for offset in -MATCH_TOLERANCE_MICROS..=MATCH_TOLERANCE_MICROS {
                blocked.insert(micros + offset);
            }
        }
    }
    let is_free = |value: f64| norm6_micros(value).is_none_or(|m| !blocked.contains(&m));
    let mut rng = rand::rng();
    let mut last = 0.0;
    for _ in 0..DUST_ATTEMPTS {
        let raw = amount_toman as f64 / price as f64;
        last = round6(raw + raw * (CRYPTO_TAX_PERCENT / 100.0) + rng.random_range(0.0..=0.0001));
        if is_free(last) {
            return Ok(last);
        }
    }
    for step in 1..=DUST_ATTEMPTS {
        let bumped = round6(last + step as f64 * 0.000001);
        if is_free(bumped) {
            return Ok(bumped);
        }
    }
    anyhow::bail!("could not allocate unique crypto amount")
}

pub fn calculate_star_amount(usd_price: i64, amount_toman: i64) -> i64 {
    let toman_per_star = usd_price as f64 * STAR_USD_PRICE;
    let stars = amount_toman as f64 / toman_per_star;
    (stars.ceil() as i64).max(1)
}

async fn build_star_invoice(
    ctx: &Ctx,
    user_id: i64,
    amount: i64,
) -> anyhow::Result<(StarsTransaction, tl::enums::InputMedia, i64)> {
    let db = &ctx.app.db;
    let settings = settings_repo::get_settings(db)
        .await
        .ok_or_else(|| anyhow::anyhow!("settings row is missing"))?;
    let usd = settings.get_i64("arz_usd").unwrap_or(0);
    let stars = calculate_star_amount(usd, amount);
    let tx = stars_transactions::create(db, user_id, amount, stars, "pending").await?;
    let invoice = tl::enums::Invoice::Invoice(tl::types::Invoice {
        test: false,
        name_requested: false,
        phone_requested: false,
        email_requested: false,
        shipping_address_requested: false,
        flexible: false,
        phone_to_provider: false,
        email_to_provider: false,
        recurring: false,
        currency: "XTR".into(),
        prices: vec![tl::enums::LabeledPrice::Price(tl::types::LabeledPrice {
            label: fa("stars_payment.price_label").into(),
            amount: stars,
        })],
        max_tip_amount: None,
        suggested_tip_amounts: None,
        terms_url: None,
        subscription_period: None,
    });
    let media = tl::enums::InputMedia::Invoice(Box::new(tl::types::InputMediaInvoice {
        title: fa("stars_payment.invoice_title").into(),
        description: fa("stars_payment.invoice_description").into(),
        photo: None,
        invoice,
        payload: format!("stars:{}", tx.id).into_bytes(),
        provider: Some(String::new()),
        provider_data: tl::enums::DataJson::Json(tl::types::DataJson { data: "{}".into() }),
        start_param: Some("stars-pay".into()),
        extended_media: None,
    }));
    Ok((tx, media, stars))
}

pub async fn send_star_invoice(ctx: &Ctx, user_id: i64, amount: i64) -> anyhow::Result<()> {
    let (tx, media, stars) = build_star_invoice(ctx, user_id, amount).await?;
    let caption = fa_with(
        "stars_payment.invoice",
        &[
            ("invoice", &tx.invoice_no),
            ("amount", &fmt_int_commas(amount)),
            ("stars", &stars),
        ],
    );
    if let Some(message_id) = ctx
        .tg
        .send_media_message(user_id, media, &caption, ParseMode::Html)
        .await?
    {
        stars_transactions::update(
            &ctx.app.db,
            tx.id,
            vec![("message_id", i64::from(message_id).into())],
        )
        .await?;
    }
    Ok(())
}

pub async fn create_star_invoice_link(
    ctx: &Ctx,
    user_id: i64,
    amount: i64,
) -> anyhow::Result<(StarsTransaction, String, i64)> {
    let (tx, media, stars) = build_star_invoice(ctx, user_id, amount).await?;
    let exported = ctx
        .tg
        .invoke(tl::functions::payments::ExportInvoice { invoice_media: media })
        .await?;
    let tl::enums::payments::ExportedInvoice::Invoice(exported) = exported;
    if exported.url.is_empty() {
        return Err(TopupError(fa("stars_payment.link_failed").into()).into());
    }
    Ok((tx, exported.url, stars))
}
