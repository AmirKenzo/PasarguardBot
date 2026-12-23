pub mod nano;
pub mod pol;
pub mod ton;
pub mod trx;
pub mod usdt;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::DateTime;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_domain::models::{CryptoPayments, Settings, Wallet};
use pgb_domain::pyfmt::{float_repr, fmt_int_commas};
pub use pgb_domain::repo::cryptopayments::{CRYPTO_EXPIRY_GRACE_SECONDS, CRYPTO_INVOICE_TTL_SECONDS};
use pgb_domain::repo::{cryptopayments, settings as settings_repo, wallets};
use pgb_telegram::ParseMode;
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::Value;

use super::support::{
    calculate_payment_bonus, first_truthy, get, http_client, inline_row, log_followup_failure, log_type,
    py_commas, py_int, py_str, send_text, setting, setting_f64, truthy,
};
use crate::billing::direct_pay;
use crate::{Ctx, LogText};

pub const CRYPTO_TX_TIME_TOLERANCE_SECONDS: i64 = 2 * 60;
const TX_HASH_MAX_LENGTH: usize = 128;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

pub fn py_decimal(text: &str) -> anyhow::Result<Decimal> {
    let cleaned = text.trim().replace('_', "");
    let parsed = if cleaned.contains(['e', 'E']) {
        Decimal::from_scientific(&cleaned)
    } else {
        cleaned.parse::<Decimal>()
    };
    parsed.map_err(|_| anyhow::anyhow!("invalid decimal literal: {text:?}"))
}

// Some endpoints carry their API key in the URL, so it must not reach the logs.
fn without_url(err: anyhow::Error) -> anyhow::Error {
    match err.downcast::<reqwest::Error>() {
        Ok(err) => err.without_url().into(),
        Err(err) => err,
    }
}

pub fn quantize(value: Decimal, places: u32) -> Decimal {
    value.round_dp_with_strategy(places, RoundingStrategy::MidpointNearestEven)
}

pub fn decimal_to_f64(value: Decimal) -> anyhow::Result<f64> {
    Ok(value.normalize().to_string().parse()?)
}

pub fn amount_matches(payment_amount: &str, transfer: f64) -> anyhow::Result<bool> {
    let left = quantize(py_decimal(payment_amount)?, 6);
    let right = quantize(py_decimal(&float_repr(transfer))?, 6);
    Ok((left - right).abs() <= Decimal::new(1, 6))
}

pub fn tx_seconds(timestamp: &Value) -> Option<i64> {
    let value = if truthy(timestamp) { py_int(timestamp)? } else { 0 };
    if value <= 0 {
        return None;
    }
    Some(if value > 10_000_000_000 {
        value.div_euclid(1000)
    } else {
        value
    })
}

pub fn tx_within_invoice_window(
    tx_time: Option<i64>,
    createtime: i64,
    now: i64,
    allow_unknown: bool,
) -> bool {
    match tx_time {
        None => allow_unknown && now - createtime <= CRYPTO_INVOICE_TTL_SECONDS,
        Some(time) => {
            createtime <= time
                && time <= createtime + CRYPTO_INVOICE_TTL_SECONDS + CRYPTO_TX_TIME_TOLERANCE_SECONDS
        }
    }
}

pub fn is_invoice_overdue(createtime: i64, now: i64) -> bool {
    now - createtime > CRYPTO_INVOICE_TTL_SECONDS + CRYPTO_EXPIRY_GRACE_SECONDS
}

pub fn chain_tx_id(tx: &Value) -> Option<String> {
    if let Some(value) = first_truthy(tx, &["hash", "transactionHash", "txID", "txid", "id"]) {
        return Some(py_str(value));
    }
    match get(tx, "transaction_id") {
        Value::Object(nested) => nested.get("hash").filter(|hash| truthy(hash)).map(py_str),
        nested if truthy(nested) => Some(py_str(nested)),
        _ => None,
    }
}

pub fn chain_tx_hash(tx: &Value) -> Option<String> {
    chain_tx_id(tx).filter(|id| !id.is_empty() && id != "N/A" && id.chars().count() <= TX_HASH_MAX_LENGTH)
}

pub enum Fact {
    Amount {
        title: &'static str,
        unit: &'static str,
    },
    Network(fn(&CryptoPayments) -> String),
    Price {
        title: &'static str,
        setting: &'static str,
    },
}

impl Fact {
    fn title(&self, lang: &str) -> String {
        let key = match self {
            Self::Amount { title, .. } | Self::Price { title, .. } => title,
            Self::Network(_) => "crypto_invoice.network",
        };
        I18n::global().t(key, Some(lang), &[])
    }
}

pub const USD_PRICE: Fact = Fact::Price {
    title: "crypto_invoice.rate_usd",
    setting: "arz_usd",
};

fn credit_line(
    fact: &Fact,
    payment: &CryptoPayments,
    settings: &Settings,
    bold_emoji: bool,
    lang: &str,
) -> String {
    let title = fact.title(lang);
    let (emoji, value) = match fact {
        Fact::Amount { unit, .. } => ("💎", format!("<code>{}</code> {unit}", payment.amount)),
        Fact::Network(name) => ("🧬", format!("<code>{}</code>", name(payment))),
        Fact::Price { setting: key, .. } => {
            let toman = I18n::global().t("crypto_invoice.toman", Some(lang), &[]);
            let price = py_commas(&setting(settings, key));
            ("📊", format!("<code>{price}</code> {toman}"))
        }
    };
    if bold_emoji {
        format!("<b>{emoji} {title}:</b> {value}\n")
    } else {
        format!("{emoji} <b>{title}:</b> {value}\n")
    }
}

fn expiry_user_line(
    fact: &Fact,
    payment: &CryptoPayments,
    settings: &Settings,
    lists_prices: bool,
) -> String {
    let title = fact.title(DEFAULT_LANGUAGE);
    match fact {
        Fact::Amount { unit, .. } => {
            format!("<b>💰 {title}:</b> <code>{}</code> {unit}\n", payment.amount)
        }
        Fact::Network(name) => format!("<b>🧬 {title}:</b> <code>{}</code>\n", name(payment)),
        Fact::Price { setting: key, .. } => {
            let toman = fa("crypto_invoice.toman");
            let price = py_commas(&setting(settings, key));
            if lists_prices {
                format!("<b>📊 {title}:</b> <code>{price}</code> <b>{toman}</b>\n")
            } else {
                format!("<b>📊 {title}:</b> <code>{price}</code> {toman}\n")
            }
        }
    }
}

fn expiry_log_line(fact: &Fact, payment: &CryptoPayments, settings: &Settings, lang: &str) -> String {
    let title = fact.title(lang);
    match fact {
        Fact::Amount { .. } => format!("💰 {title}: <code>{}</code>\n", payment.amount),
        Fact::Network(name) => format!("🧬 {title}: {}\n", name(payment)),
        Fact::Price { setting: key, .. } => {
            let toman = I18n::global().t("crypto_invoice.thousand_toman", Some(lang), &[]);
            let price = py_commas(&setting(settings, key));
            format!("📊 {title}: <code>{price}</code> {toman}\n")
        }
    }
}

pub fn utc_text(seconds: f64) -> Option<String> {
    if !seconds.is_finite() {
        return None;
    }
    let micros = (seconds * 1_000_000.0).round() as i64;
    let at = DateTime::from_timestamp_micros(micros)?;
    Some(at.format("%Y-%m-%d %H:%M:%S UTC").to_string())
}

fn timestamp_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        _ => None,
    }
}

pub struct TxDetails {
    pub hash: String,
    pub from: String,
    pub to: String,
    pub timestamp: Value,
    pub block: String,
    pub confirmed: bool,
    pub explorer: Option<(&'static str, String)>,
}

#[async_trait]
pub trait CryptoChain: Send + Sync {
    type Item: Send + Sync;
    type Prep: Send + Sync;

    fn arz(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn asset(&self) -> &'static str;
    fn expiry_tag(&self) -> &'static str;
    fn block_label(&self) -> &'static str;
    fn credit_facts(&self) -> &[Fact];
    fn expiry_facts(&self) -> &[Fact];
    fn allow_untimed(&self) -> bool {
        false
    }
    fn expire_without_wallet(&self) -> bool {
        false
    }
    fn lists_prices(&self) -> bool {
        true
    }

    fn prepare(&self, ctx: &Ctx, wallet: Option<&Wallet>) -> Option<Self::Prep>;
    // Must fail when the explorer gave no usable answer; an empty list means no transfers.
    async fn fetch(
        &self,
        http: &reqwest::Client,
        prep: &Self::Prep,
        address: &str,
        pending: &[CryptoPayments],
    ) -> anyhow::Result<Vec<Self::Item>>;
    fn tx_time(&self, item: &Self::Item) -> anyhow::Result<Option<i64>>;
    fn accepts(&self, item: &Self::Item, payment_amount: &str, address: &str) -> anyhow::Result<bool>;
    fn tx_details(&self, item: &Self::Item, address: &str) -> TxDetails;
    fn tx_hash(&self, item: &Self::Item) -> Option<String>;
    fn tx_time_text(&self, timestamp: f64) -> Option<String> {
        utc_text(timestamp)
    }
    fn log_candidates(&self, _payment: &CryptoPayments, _candidates: &[&Self::Item]) {}
    fn inspect_candidate(&self, _item: &Self::Item, _payment: &CryptoPayments, _address: &str) {}
}

fn bonus_lines(key: &str, settings: &Settings, bonus: i64, total_amount: i64, lang: &str) -> String {
    if bonus <= 0 {
        return String::new();
    }
    I18n::global().t(
        key,
        Some(lang),
        &[
            ("bonus", &fmt_int_commas(bonus)),
            ("percent", &py_str(&setting(settings, "crypto_bonus_percent"))),
            ("total", &fmt_int_commas(total_amount)),
        ],
    )
}

fn format_user_payment_message<C: CryptoChain>(
    chain: &C,
    payment: &CryptoPayments,
    settings: &Settings,
    bonus: i64,
    total_amount: i64,
    new_amount: i64,
) -> String {
    let facts: String = chain
        .credit_facts()
        .iter()
        .map(|fact| {
            let bold_emoji = !chain.lists_prices() && matches!(fact, Fact::Price { .. });
            credit_line(fact, payment, settings, bold_emoji, DEFAULT_LANGUAGE)
        })
        .collect();
    let bonus = bonus_lines(
        "crypto_invoice.bonus",
        settings,
        bonus,
        total_amount,
        DEFAULT_LANGUAGE,
    );
    fa_with(
        "crypto_invoice.paid",
        &[
            ("order_id", &payment.order_id),
            ("amount", &fmt_int_commas(payment.amount_irt)),
            ("bonus", &bonus),
            ("facts", &facts),
            ("balance", &fmt_int_commas(new_amount)),
            ("coin", &payment.arz.as_deref().unwrap_or("None")),
        ],
    )
}

#[allow(clippy::too_many_arguments)]
fn format_admin_log_message<C: CryptoChain>(
    chain: &C,
    payment: &CryptoPayments,
    settings: &Settings,
    bonus: i64,
    total_amount: i64,
    new_amount: i64,
    details: &TxDetails,
) -> LogText {
    let tx_time = if truthy(&details.timestamp) {
        timestamp_number(&details.timestamp)
            .and_then(|ts| chain.tx_time_text(ts))
            .unwrap_or_else(|| "N/A".to_string())
    } else {
        "N/A".to_string()
    };
    let bonus_key = if chain.lists_prices() {
        "admin_logs.crypto_bonus"
    } else {
        "crypto_invoice.bonus"
    };
    let status_key = if details.confirmed {
        "admin_logs.crypto_tx_confirmed"
    } else {
        "admin_logs.crypto_tx_pending"
    };
    let render = |lang: &str| {
        let i18n = I18n::global();
        let facts: String = chain
            .credit_facts()
            .iter()
            .map(|fact| credit_line(fact, payment, settings, true, lang))
            .collect();
        let explorer = details
            .explorer
            .as_ref()
            .map(|(key, tx)| i18n.t(key, Some(lang), &[("tx", tx)]))
            .unwrap_or_default();
        i18n.t(
            "admin_logs.crypto_paid",
            Some(lang),
            &[
                ("user_id", &payment.user_id),
                ("order_id", &payment.order_id),
                ("amount", &fmt_int_commas(payment.amount_irt)),
                (
                    "bonus",
                    &bonus_lines(bonus_key, settings, bonus, total_amount, lang),
                ),
                ("facts", &facts),
                ("balance", &fmt_int_commas(new_amount)),
                ("hash", &details.hash),
                ("from", &details.from),
                ("to", &details.to),
                ("time", &tx_time),
                ("block_label", &i18n.t(chain.block_label(), Some(lang), &[])),
                ("block", &details.block),
                ("status", &i18n.t(status_key, Some(lang), &[])),
                ("explorer", &explorer),
                ("coin", &payment.arz.as_deref().unwrap_or("None")),
            ],
        )
    };
    LogText::new(render(DEFAULT_LANGUAGE), render("en"))
}

async fn confirm_payment<C: CryptoChain>(
    ctx: &Ctx,
    chain: &C,
    payment: &CryptoPayments,
    settings: &Settings,
    details: &TxDetails,
    paytime: i64,
    tx_hash: &str,
) {
    let db = &ctx.app.db;
    let bonus = calculate_payment_bonus(
        payment.amount_irt,
        settings.flag("crypto_bonus_enabled"),
        setting_f64(settings, "crypto_bonus_percent"),
    );
    let total_amount = payment.amount_irt + bonus;
    // Conditional update on a Pending row: a second run (or a reused tx hash) credits nothing.
    let Some((payment, new_amount)) =
        cryptopayments::approve_and_credit(db, payment.order_id, total_amount, Some(paytime), Some(tx_hash))
            .await
    else {
        tracing::warn!(
            "{} payment already processed or invalid: order_id={}",
            chain.asset(),
            payment.order_id
        );
        return;
    };
    let balance_btn = inline_row(fa_with(
        "ir_gateway.balance_button",
        &[("balance", &fmt_int_commas(new_amount))],
    ));
    let followup = |step: &str| {
        format!(
            "{} credit {step} failed: order_id={} user={}",
            chain.asset(),
            payment.order_id,
            payment.user_id
        )
    };
    let fulfilled =
        match direct_pay::try_fulfill_after_crypto_credit(ctx, payment.order_id, payment.user_id).await {
            Ok(fulfilled) => fulfilled,
            Err(err) => {
                log_followup_failure(&err, &followup("direct pay"));
                false
            }
        };
    if !fulfilled {
        let user_message =
            format_user_payment_message(chain, &payment, settings, bonus, total_amount, new_amount);
        if let Err(err) = send_text(
            ctx,
            payment.user_id,
            &user_message,
            ParseMode::Html,
            Some(balance_btn.clone()),
        )
        .await
        {
            log_followup_failure(&err, &followup("user message"));
        }
    }
    let admin_message = format_admin_log_message(
        chain,
        &payment,
        settings,
        bonus,
        total_amount,
        new_amount,
        details,
    );
    ctx.enqueue_log_with_buttons(log_type::CRYPTO, admin_message, balance_btn)
        .await;
}

async fn expire_payment<C: CryptoChain>(
    ctx: &Ctx,
    chain: &C,
    payment: &CryptoPayments,
    settings: &Settings,
) -> anyhow::Result<()> {
    if !cryptopayments::expire_payment(&ctx.app.db, payment.order_id).await {
        return Ok(());
    }
    direct_pay::cancel_after_crypto_expire(ctx, payment.order_id, payment.user_id).await;
    let notify = async {
        if let Some(msg_id) = payment.msg_id.filter(|id| *id != 0) {
            super::support::delete_message(ctx, payment.user_id, msg_id).await;
        }
        let facts: String = chain
            .expiry_facts()
            .iter()
            .map(|fact| expiry_user_line(fact, payment, settings, chain.lists_prices()))
            .collect();
        let user_message = fa_with(
            "crypto_invoice.expired",
            &[
                ("order_id", &payment.order_id),
                ("amount", &fmt_int_commas(payment.amount_irt)),
                ("facts", &facts),
            ],
        );
        send_text(
            ctx,
            payment.user_id,
            &user_message,
            ParseMode::Html,
            Some(inline_row(fa("invoice_expiry.button"))),
        )
        .await?;
        let render = |lang: &str| {
            let facts: String = chain
                .expiry_facts()
                .iter()
                .filter(|fact| chain.lists_prices() || !matches!(fact, Fact::Price { .. }))
                .map(|fact| expiry_log_line(fact, payment, settings, lang))
                .collect();
            I18n::global().t(
                "admin_logs.crypto_expired",
                Some(lang),
                &[
                    ("user_id", &payment.user_id),
                    ("order_id", &payment.order_id),
                    ("amount", &fmt_int_commas(payment.amount_irt)),
                    ("facts", &facts),
                    ("tag", &chain.expiry_tag()),
                ],
            )
        };
        let log = LogText::new(render(DEFAULT_LANGUAGE), render("en"));
        ctx.enqueue_log_text(log_type::CRYPTO, log).await;
        anyhow::Ok(())
    };
    if let Err(err) = notify.await {
        log_followup_failure(
            &err,
            &format!(
                "{} invoice {} (user={}) expired but notify failed",
                chain.asset(),
                payment.order_id,
                payment.user_id
            ),
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn match_payments<C: CryptoChain>(
    ctx: &Ctx,
    chain: &C,
    http: &reqwest::Client,
    prep: &C::Prep,
    address: &str,
    pending: &[CryptoPayments],
    settings: &Settings,
    now: i64,
) -> anyhow::Result<Option<HashSet<i64>>> {
    let mut matched = HashSet::new();
    let items = match chain.fetch(http, prep, address, pending).await {
        Ok(items) => items,
        Err(err) => {
            tracing::error!("{} transfers could not be read: {err:#}", chain.label());
            return Ok(None);
        }
    };
    let hashes: Vec<Option<String>> = items.iter().map(|item| chain.tx_hash(item)).collect();
    // Transfers that already paid an invoice (this or an earlier run) never pay another.
    let mut consumed = cryptopayments::get_used_tx_hashes(&ctx.app.db, &hashes).await;
    for payment in pending {
        let mut candidates = Vec::new();
        for item in &items {
            if tx_within_invoice_window(
                chain.tx_time(item)?,
                payment.createtime,
                now,
                chain.allow_untimed(),
            ) {
                candidates.push(item);
            }
        }
        chain.log_candidates(payment, &candidates);
        for item in candidates {
            chain.inspect_candidate(item, payment, address);
            let txid = chain.tx_hash(item);
            if txid.as_ref().is_some_and(|hash| consumed.contains(hash)) {
                continue;
            }
            if !chain.accepts(item, &payment.amount, address)? {
                continue;
            }
            let Some(txid) = txid else {
                tracing::warn!(
                    "{} tx without a hash skipped for payment {}",
                    chain.label(),
                    payment.order_id
                );
                continue;
            };
            consumed.insert(txid.clone());
            matched.insert(payment.order_id);
            let details = chain.tx_details(item, address);
            let paytime = pgb_core::time::now_secs();
            confirm_payment(ctx, chain, payment, settings, &details, paytime, &txid).await;
            break;
        }
    }
    Ok(Some(matched))
}

pub async fn run_chain<C: CryptoChain>(
    ctx: &Ctx,
    chain: &C,
    http: &reqwest::Client,
    settings: &Settings,
) -> anyhow::Result<()> {
    let db = &ctx.app.db;
    let mut matched = Some(HashSet::new());
    let (pending, now) = if chain.expire_without_wallet() {
        let pending = cryptopayments::get_pending_by_arz(db, chain.arz()).await;
        if pending.is_empty() {
            return Ok(());
        }
        let now = pgb_core::time::now_secs();
        let wallet = wallets::get_wallet_by_type(db, chain.arz()).await;
        if let (Some(prep), Some(wallet)) = (chain.prepare(ctx, wallet.as_ref()), wallet.as_ref()) {
            matched =
                match_payments(ctx, chain, http, &prep, &wallet.address, &pending, settings, now).await?;
        }
        (pending, now)
    } else {
        let wallet = wallets::get_wallet_by_type(db, chain.arz()).await;
        let Some(prep) = chain.prepare(ctx, wallet.as_ref()) else {
            return Ok(());
        };
        let Some(wallet) = wallet else {
            return Ok(());
        };
        let pending = cryptopayments::get_pending_by_arz(db, chain.arz()).await;
        if pending.is_empty() {
            return Ok(());
        }
        let now = pgb_core::time::now_secs();
        matched = match_payments(ctx, chain, http, &prep, &wallet.address, &pending, settings, now).await?;
        (pending, now)
    };
    // Without the explorer a paid invoice looks like an unpaid one.
    let Some(matched) = matched else {
        return Ok(());
    };
    for payment in &pending {
        if matched.contains(&payment.order_id) || !is_invoice_overdue(payment.createtime, now) {
            continue;
        }
        expire_payment(ctx, chain, payment, settings).await?;
    }
    Ok(())
}

pub async fn load_settings(ctx: &Ctx) -> anyhow::Result<Arc<Settings>> {
    settings_repo::get_settings(&ctx.app.db)
        .await
        .ok_or_else(|| anyhow::anyhow!("settings row is missing"))
}

pub async fn check_chain<C: CryptoChain>(ctx: &Ctx, chain: &C) -> anyhow::Result<()> {
    let settings = load_settings(ctx).await?;
    let http = http_client(HTTP_TIMEOUT);
    run_chain(ctx, chain, &http, &settings).await
}

pub fn client() -> reqwest::Client {
    http_client(HTTP_TIMEOUT)
}

pub async fn check_trx(ctx: &Ctx) -> anyhow::Result<()> {
    check_chain(ctx, &trx::TrxChain).await
}

pub async fn check_ton(ctx: &Ctx) -> anyhow::Result<()> {
    let testnet = ctx.app.config.ton_testnet_mode.as_deref() == Some("testnet");
    check_chain(ctx, &ton::TonChain { testnet }).await
}

pub async fn check_pol(ctx: &Ctx) -> anyhow::Result<()> {
    check_chain(ctx, &pol::PolChain).await
}

pub async fn check_nano(ctx: &Ctx) -> anyhow::Result<()> {
    check_chain(ctx, &nano::NanoChain).await
}

pub async fn check_usdt(ctx: &Ctx) -> anyhow::Result<()> {
    usdt::check_trc20(ctx).await
}

pub async fn check_usdt_networks(ctx: &Ctx) -> anyhow::Result<()> {
    usdt::check_networks(ctx).await
}
