use std::collections::HashSet;
use std::time::Duration;

use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_core::send_queue::Button;
use pgb_domain::models::{IrGatewayPayment, Settings};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{ir_gateway_payments, settings as settings_repo};
use pgb_telegram::ParseMode;
use serde_json::{Map, Value, json};

use super::support::{
    calculate_payment_bonus, http_client, inline_row, log_type, py_int, py_str, send_text, truthy,
};
use crate::billing::direct_pay;
use crate::{Ctx, LogText};

const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
pub const POLL_BATCH: i64 = 30;
// An invoice may have been paid while its provider does not answer, so it stays open longer.
const UNVERIFIED_EXPIRY_SECONDS: f64 = 24.0 * 60.0 * 60.0;

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct GatewayError {
    pub message: String,
    pub code: Option<i64>,
    unreachable: bool,
}

impl GatewayError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
            unreachable: false,
        }
    }

    fn unreachable(message: impl Into<String>) -> Self {
        Self {
            unreachable: true,
            ..Self::new(message)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Paid,
    Unpaid,
    Failed,
}

pub struct VerifyResult {
    pub outcome: Outcome,
    pub ref_id: Option<String>,
    pub card_pan: Option<String>,
    pub detail: Option<String>,
}

impl VerifyResult {
    fn other(outcome: Outcome, detail: String) -> Self {
        Self {
            outcome,
            ref_id: None,
            card_pan: None,
            detail: Some(detail),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    Zarinpal,
    Zibal,
}

const ZARINPAL_SANDBOX_MERCHANT: &str = "00000000-0000-0000-0000-000000000000";
const ZIBAL_SANDBOX_MERCHANT: &str = "zibal";

fn is_uuid(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    let lengths = [8, 4, 4, 4, 12];
    parts.len() == 5
        && parts
            .iter()
            .zip(lengths)
            .all(|(part, len)| part.len() == len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

impl Provider {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "zarinpal" => Some(Self::Zarinpal),
            "zibal" => Some(Self::Zibal),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Zarinpal => "zarinpal",
            Self::Zibal => "zibal",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Zarinpal => fa("payment_gateways.zarinpal"),
            Self::Zibal => fa("payment_gateways.zibal"),
        }
    }

    fn hashtag(self) -> String {
        self.title().replace(' ', "_")
    }

    fn merchant_for(self, stored: &str, sandbox: bool) -> String {
        match self {
            Self::Zarinpal if sandbox && !is_uuid(stored.trim()) => ZARINPAL_SANDBOX_MERCHANT.to_string(),
            Self::Zarinpal => stored.to_string(),
            Self::Zibal if sandbox => ZIBAL_SANDBOX_MERCHANT.to_string(),
            Self::Zibal => stored.to_string(),
        }
    }

    async fn post_json(
        self,
        base_url: &str,
        path: &str,
        body: Value,
    ) -> Result<(u16, String, Option<Value>), GatewayError> {
        let http = http_client(HTTP_TIMEOUT);
        let response = http
            .post(format!("{base_url}{path}"))
            .header("Accept", "application/json")
            .json(&body)
            .send()
            .await;
        let failed = |err: reqwest::Error| {
            tracing::error!("{} request {path} failed: {err}", self.key());
            GatewayError::unreachable(fa_with("ir_gateway.unreachable", &[("title", &self.title())]))
        };
        let response = response.map_err(failed)?;
        let status = response.status().as_u16();
        let text = response.text().await.map_err(failed)?;
        let parsed = serde_json::from_str::<Value>(&text).ok();
        Ok((status, text, parsed))
    }

    async fn zarinpal_call(
        self,
        merchant: &str,
        sandbox: bool,
        path: &str,
        body: Map<String, Value>,
    ) -> Result<(i64, Map<String, Value>), GatewayError> {
        if merchant.is_empty() {
            return Err(GatewayError::new(fa("ir_gateway.zarinpal_merchant_missing")));
        }
        let base = if sandbox {
            "https://sandbox.zarinpal.com"
        } else {
            "https://payment.zarinpal.com"
        };
        let mut full = Map::new();
        full.insert("merchant_id".into(), Value::from(merchant));
        full.extend(body);
        let (status, text, raw) = self.post_json(base, path, Value::Object(full)).await?;
        let mut payload = Map::new();
        let mut code = None;
        if let Some(Value::Object(raw)) = &raw {
            if let Some(Value::Object(data)) = raw.get("data") {
                payload = data.clone();
            }
            match raw.get("errors") {
                Some(Value::Object(errors)) if errors.get("code").is_some_and(|c| !c.is_null()) => {
                    code = errors.get("code").and_then(py_int);
                    tracing::warn!(
                        "Zarinpal {path} -> code {}: {}",
                        code.map_or("None".into(), |c| c.to_string()),
                        errors.get("message").map_or("None".into(), py_str)
                    );
                }
                _ => code = payload.get("code").and_then(py_int),
            }
        }
        let Some(code) = code else {
            let snippet: String = text.chars().take(500).collect();
            tracing::warn!("Zarinpal {path} -> HTTP {status} | body={snippet}");
            let message = fa_with("ir_gateway.zarinpal_bad_answer", &[("status", &status)]);
            return Err(GatewayError {
                unreachable: status >= 500,
                ..GatewayError::new(message)
            });
        };
        Ok((code, payload))
    }

    async fn zibal_call(
        self,
        merchant: &str,
        path: &str,
        body: Map<String, Value>,
    ) -> Result<(i64, Map<String, Value>), GatewayError> {
        if merchant.is_empty() {
            return Err(GatewayError::new(fa("ir_gateway.zibal_merchant_missing")));
        }
        let mut full = Map::new();
        full.insert("merchant".into(), Value::from(merchant));
        full.extend(body);
        let (status, text, data) = self
            .post_json("https://gateway.zibal.ir", path, Value::Object(full))
            .await?;
        let data = match data {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let Some(code) = data.get("result").and_then(py_int) else {
            let snippet: String = text.chars().take(500).collect();
            tracing::warn!("Zibal {path} -> HTTP {status} | body={snippet}");
            let message = fa_with("ir_gateway.zibal_bad_answer", &[("status", &status)]);
            return Err(GatewayError {
                unreachable: status >= 500,
                ..GatewayError::new(message)
            });
        };
        if code != 100 && code != 201 {
            tracing::warn!(
                "Zibal {path} -> result {code}: {}",
                data.get("message").map_or("None".into(), py_str)
            );
        }
        Ok((code, data))
    }

    pub async fn verify(
        self,
        merchant: &str,
        sandbox: bool,
        authority: &str,
        amount_rial: i64,
        order_id: &str,
    ) -> Result<VerifyResult, GatewayError> {
        match self {
            Self::Zarinpal => {
                // Zarinpal checks the amount itself (code -50 on mismatch).
                let mut body = Map::new();
                body.insert("amount".into(), Value::from(amount_rial));
                body.insert("authority".into(), Value::from(authority));
                let (code, payload) = self
                    .zarinpal_call(merchant, sandbox, "/pg/v4/payment/verify.json", body)
                    .await?;
                if code == 100 || code == 101 {
                    return Ok(VerifyResult {
                        outcome: Outcome::Paid,
                        ref_id: payload.get("ref_id").filter(|v| !v.is_null()).map(py_str),
                        card_pan: payload.get("card_pan").filter(|v| truthy(v)).map(py_str),
                        detail: None,
                    });
                }
                if [-50, -53, -54].contains(&code) {
                    return Ok(VerifyResult::other(Outcome::Failed, format!("code {code}")));
                }
                Ok(VerifyResult::other(Outcome::Unpaid, format!("code {code}")))
            }
            Self::Zibal => {
                let track = match py_int(&Value::from(authority)) {
                    Some(id) if id != 0 => Value::from(id),
                    _ => Value::from(authority),
                };
                let body = |track: &Value| {
                    let mut map = Map::new();
                    map.insert("trackId".into(), track.clone());
                    map
                };
                let (code, mut data) = self.zibal_call(merchant, "/v1/verify", body(&track)).await?;
                if code == 201 && data.get("amount").is_none_or(Value::is_null) {
                    // A repeated verify may omit the details; inquiry returns them.
                    let (inquiry_code, inquiry) =
                        self.zibal_call(merchant, "/v1/inquiry", body(&track)).await?;
                    if inquiry_code == 100 {
                        let mut merged = inquiry;
                        for (key, value) in data {
                            if !value.is_null() {
                                merged.insert(key, value);
                            }
                        }
                        data = merged;
                    }
                }
                if code == 100 || code == 201 {
                    // Zibal's verify does not take the amount, so it is checked here.
                    let paid_amount = data.get("amount").and_then(py_int);
                    if let Some(paid) = paid_amount
                        && paid != amount_rial
                    {
                        return Ok(VerifyResult::other(
                            Outcome::Failed,
                            format!("amount {paid} != {amount_rial}"),
                        ));
                    }
                    if let Some(reported) = data.get("orderId").filter(|v| truthy(v))
                        && py_str(reported) != order_id
                    {
                        return Ok(VerifyResult::other(
                            Outcome::Failed,
                            format!("orderId {} != {order_id}", py_str(reported)),
                        ));
                    }
                    return Ok(VerifyResult {
                        outcome: Outcome::Paid,
                        ref_id: data.get("refNumber").filter(|v| !v.is_null()).map(py_str),
                        card_pan: data.get("cardNumber").filter(|v| truthy(v)).map(py_str),
                        detail: None,
                    });
                }
                if code == 203 {
                    return Ok(VerifyResult::other(Outcome::Failed, "invalid trackId".into()));
                }
                Ok(VerifyResult::other(Outcome::Unpaid, format!("result {code}")))
            }
        }
    }
}

fn gateway_settings(settings: &Settings, key: &str) -> Map<String, Value> {
    let mut merged = match json!({
        "enabled": false,
        "sandbox": true,
        "merchant": "",
        "deposit_min": 10000,
        "deposit_max": 10000000,
        "bonus_enabled": false,
        "bonus_percent": 0,
    }) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    if let Some(Value::Object(all)) = settings.get("ir_gateways")
        && let Some(Value::Object(stored)) = all.get(key)
    {
        for (name, value) in stored {
            if let Some(known) = merged.get_mut(name) {
                *known = value.clone();
            }
        }
    }
    merged
}

fn merchant_for(settings: &Settings, provider: Provider, sandbox: bool) -> String {
    let values = gateway_settings(settings, provider.key());
    let stored = match values.get("merchant") {
        Some(value) if truthy(value) => py_str(value).trim().to_string(),
        _ => String::new(),
    };
    provider.merchant_for(&stored, sandbox)
}

fn test_tag(sandbox: bool, lang: &str) -> String {
    if sandbox {
        I18n::global().t("admin_logs.gateway_test_tag", Some(lang), &[])
    } else {
        String::new()
    }
}

fn bonus_percent(settings: &Settings, key: &str) -> anyhow::Result<i64> {
    let values = gateway_settings(settings, key);
    if !values.get("bonus_enabled").is_some_and(truthy) {
        return Ok(0);
    }
    match values.get("bonus_percent") {
        Some(value) if truthy(value) => py_int(value).ok_or_else(|| anyhow::anyhow!("invalid bonus_percent")),
        _ => Ok(0),
    }
}

pub fn status_label(status: &str) -> String {
    match status {
        "pending" => fa("ir_gateway.status_pending"),
        "completed" => fa("ir_gateway.status_paid"),
        "failed" => fa("ir_gateway.status_failed"),
        "canceled" => fa("ir_gateway.status_canceled"),
        "expired" => fa("ir_gateway.status_expired"),
        "" => fa("ir_gateway.status_unknown"),
        other => other,
    }
    .to_string()
}

pub fn gateway_title(key: &str) -> String {
    Provider::from_key(key).map_or_else(|| key.to_string(), |p| p.title().to_string())
}

async fn notify_user(ctx: &Ctx, payment: &IrGatewayPayment, text: &str, rows: Option<Vec<Vec<Button>>>) {
    if let Err(err) = send_text(ctx, payment.user_id, text, ParseMode::Html, rows).await {
        tracing::warn!(
            "{} user notify failed for {}: {err}",
            payment.gateway,
            payment.user_id
        );
    }
}

pub async fn verify_payment(
    ctx: &Ctx,
    payment: IrGatewayPayment,
    buyer_canceled: bool,
) -> anyhow::Result<IrGatewayPayment> {
    verify_unless_down(ctx, payment, buyer_canceled, &mut HashSet::new()).await
}

async fn verify_unless_down(
    ctx: &Ctx,
    payment: IrGatewayPayment,
    buyer_canceled: bool,
    down: &mut HashSet<(Provider, bool)>,
) -> anyhow::Result<IrGatewayPayment> {
    let Some(authority) = payment.authority.clone().filter(|a| !a.is_empty()) else {
        return Ok(payment);
    };
    if !ir_gateway_payments::OPEN_STATUSES.contains(&payment.status.as_str()) {
        return Ok(payment);
    }
    let Some(provider) = Provider::from_key(&payment.gateway) else {
        tracing::error!(
            "Payment {} belongs to unknown gateway {:?}",
            payment.order_id,
            payment.gateway
        );
        return Ok(payment);
    };
    let db = &ctx.app.db;
    let settings = settings_repo::get_settings(db)
        .await
        .ok_or_else(|| anyhow::anyhow!("settings row is missing"))?;
    let age = pgb_core::time::now_f64() - payment.created_at as f64;
    let expired = age > ir_gateway_payments::LOCAL_EXPIRY_SECONDS as f64;
    let target = (provider, payment.sandbox);
    let result = if down.contains(&target) {
        Err(GatewayError::unreachable("skipped, no answer in this run"))
    } else {
        provider
            .verify(
                &merchant_for(&settings, provider, payment.sandbox),
                payment.sandbox,
                &authority,
                payment.amount * 10,
                &payment.order_id,
            )
            .await
    };
    let result = match result {
        Ok(result) => result,
        Err(err) => {
            tracing::warn!(
                "{} verify failed for {}: {}",
                provider.key(),
                payment.order_id,
                err.message
            );
            if err.unreachable {
                down.insert(target);
            }
            if age > UNVERIFIED_EXPIRY_SECONDS {
                return close_payment(ctx, payment, "expired").await;
            }
            ir_gateway_payments::update(db, payment.id, Vec::new()).await?;
            return Ok(payment);
        }
    };
    match result.outcome {
        Outcome::Paid => credit_payment(ctx, &settings, provider, payment, result).await,
        Outcome::Failed => {
            tracing::error!(
                "{} verify for {} can never succeed ({}); closing",
                provider.key(),
                payment.order_id,
                result.detail.as_deref().unwrap_or("None")
            );
            close_payment(ctx, payment, "failed").await
        }
        Outcome::Unpaid if buyer_canceled => close_payment(ctx, payment, "canceled").await,
        Outcome::Unpaid if expired => close_payment(ctx, payment, "expired").await,
        Outcome::Unpaid => {
            ir_gateway_payments::update(db, payment.id, Vec::new()).await?;
            Ok(payment)
        }
    }
}

fn truncated(value: Option<String>, max: usize) -> Option<String> {
    value
        .filter(|v| !v.is_empty())
        .map(|v| v.chars().take(max).collect())
}

async fn credit_payment(
    ctx: &Ctx,
    settings: &Settings,
    provider: Provider,
    payment: IrGatewayPayment,
    result: VerifyResult,
) -> anyhow::Result<IrGatewayPayment> {
    let db = &ctx.app.db;
    let percent = bonus_percent(settings, provider.key())?;
    let bonus = calculate_payment_bonus(payment.amount, percent > 0, percent as f64);
    let total_amount = payment.amount + bonus;
    let ref_id = truncated(result.ref_id, 64);
    let card_pan = truncated(result.card_pan, 32);
    let Some((payment, new_balance)) = ir_gateway_payments::approve_and_credit(
        db,
        payment.id,
        total_amount,
        ref_id.as_deref(),
        card_pan.as_deref(),
    )
    .await
    else {
        return Ok(ir_gateway_payments::get(db, payment.id).await?.unwrap_or(payment));
    };

    let user_test_tag = test_tag(payment.sandbox, DEFAULT_LANGUAGE);
    let balance_btn = inline_row(fa_with(
        "ir_gateway.balance_button",
        &[("balance", &fmt_int_commas(new_balance))],
    ));
    let bonus_line = |lang: &str| {
        if bonus <= 0 {
            return String::new();
        }
        I18n::global().t(
            "admin_logs.gateway_bonus",
            Some(lang),
            &[("bonus", &fmt_int_commas(bonus)), ("percent", &percent)],
        )
    };
    let title = provider.title();
    let ref_text = payment
        .ref_id
        .clone()
        .filter(|r| !r.is_empty())
        .unwrap_or("—".into());
    let followups = async {
        if !direct_pay::try_fulfill_after_crypto_credit(ctx, payment.id, payment.user_id).await? {
            let user_message = fa_with(
                "ir_gateway.paid",
                &[
                    ("title", &title),
                    ("test_tag", &user_test_tag),
                    ("ref_id", &ref_text),
                    ("amount", &fmt_int_commas(payment.amount)),
                    ("bonus", &bonus_line(DEFAULT_LANGUAGE)),
                    ("balance", &fmt_int_commas(new_balance)),
                    ("gateway", &provider.key()),
                    ("order_id", &payment.order_id),
                ],
            );
            notify_user(ctx, &payment, &user_message, Some(balance_btn.clone())).await;
        }
        let card = payment
            .card_pan
            .clone()
            .filter(|c| !c.is_empty())
            .unwrap_or("—".into());
        let render = |lang: &str| {
            I18n::global().t(
                "admin_logs.gateway_paid",
                Some(lang),
                &[
                    ("hashtag", &provider.hashtag()),
                    ("test_tag", &test_tag(payment.sandbox, lang)),
                    ("title", &title),
                    ("user_id", &payment.user_id),
                    ("order_id", &payment.order_id),
                    ("ref_id", &ref_text),
                    ("card", &card),
                    ("amount", &fmt_int_commas(payment.amount)),
                    ("bonus", &bonus_line(lang)),
                    ("balance", &fmt_int_commas(new_balance)),
                ],
            )
        };
        let log = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(payment.user_id);
        ctx.enqueue_log_with_buttons(log_type::CRYPTO, log, balance_btn.clone())
            .await;
        anyhow::Ok(())
    };
    if let Err(err) = followups.await {
        tracing::error!(
            "{} post-credit notification failed for {}: {err:#}",
            provider.key(),
            payment.order_id
        );
    }
    Ok(payment)
}

async fn close_payment(
    ctx: &Ctx,
    payment: IrGatewayPayment,
    status: &str,
) -> anyhow::Result<IrGatewayPayment> {
    let db = &ctx.app.db;
    let Some(payment) = ir_gateway_payments::close_if_open(db, payment.id, status).await? else {
        return Ok(ir_gateway_payments::get(db, payment.id).await?.unwrap_or(payment));
    };
    let title = gateway_title(&payment.gateway);
    direct_pay::cancel_after_crypto_expire(ctx, payment.id, payment.user_id).await;
    let label = status_label(status);
    let text = fa_with(
        "ir_gateway.closed",
        &[
            ("title", &title),
            ("order_id", &payment.order_id),
            ("label", &label),
            ("amount", &fmt_int_commas(payment.amount)),
        ],
    );
    notify_user(ctx, &payment, &text, Some(inline_row(format!("🚫 {label}")))).await;
    let tag = Provider::from_key(&payment.gateway).map_or_else(|| payment.gateway.clone(), Provider::hashtag);
    let render = |lang: &str, status: &str| {
        I18n::global().t(
            "admin_logs.gateway_closed",
            Some(lang),
            &[
                ("hashtag", &tag),
                ("test_mark", &if payment.sandbox { " 🧪" } else { "" }),
                ("user_id", &payment.user_id),
                ("order_id", &payment.order_id),
                ("amount", &fmt_int_commas(payment.amount)),
                ("status", &status),
            ],
        )
    };
    let log = LogText::new(render(DEFAULT_LANGUAGE, &label), render("en", status)).about(payment.user_id);
    ctx.enqueue_log_text(log_type::CRYPTO, log).await;
    Ok(payment)
}

pub async fn check_payments(ctx: &Ctx) -> anyhow::Result<()> {
    let mut down = HashSet::new();
    for payment in ir_gateway_payments::list_open(&ctx.app.db, POLL_BATCH).await? {
        let gateway = payment.gateway.clone();
        let order_id = payment.order_id.clone();
        if let Err(err) = verify_unless_down(ctx, payment, false, &mut down).await {
            tracing::error!("{gateway} verify failed for {order_id}: {err:#}");
        }
    }
    Ok(())
}

pub mod panel {
    use super::*;

    const CALLBACK_PATH: &str = "/api/payments/{key}/callback";
    const TEST_AMOUNT_RIAL: i64 = 10_000;
    const ZARINPAL_PATTERN: &str =
        "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$";
    const ZIBAL_PATTERN: &str = "^[A-Za-z0-9_-]{4,64}$";

    pub const ALL_PROVIDERS: [Provider; 2] = [Provider::Zarinpal, Provider::Zibal];

    pub fn merchant_pattern(provider: Provider) -> &'static str {
        match provider {
            Provider::Zarinpal => ZARINPAL_PATTERN,
            Provider::Zibal => ZIBAL_PATTERN,
        }
    }

    pub fn merchant_hint(provider: Provider) -> &'static str {
        match provider {
            Provider::Zarinpal => fa("ir_gateway.zarinpal_merchant_hint"),
            Provider::Zibal => fa("ir_gateway.zibal_merchant_hint"),
        }
    }

    pub fn sandbox_hint(provider: Provider) -> &'static str {
        match provider {
            Provider::Zarinpal => fa("ir_gateway.zarinpal_sandbox_hint"),
            Provider::Zibal => fa("ir_gateway.zibal_sandbox_hint"),
        }
    }

    pub fn is_valid_merchant(provider: Provider, value: &str) -> bool {
        let value = value.trim();
        match provider {
            Provider::Zarinpal => is_uuid(value),
            Provider::Zibal => {
                (4..=64).contains(&value.len())
                    && value
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                    && value != ZIBAL_SANDBOX_MERCHANT
            }
        }
    }

    pub fn gateway_values(settings: &Settings, key: &str) -> Map<String, Value> {
        gateway_settings(settings, key)
    }

    pub fn stored_merchant(settings: &Settings, key: &str) -> String {
        match gateway_settings(settings, key).get("merchant") {
            Some(value) if truthy(value) => py_str(value).trim().to_string(),
            _ => String::new(),
        }
    }

    pub fn callback_url(webapp_url: &str, key: &str) -> Option<String> {
        let (scheme, netloc) = crate::payments::gateway_admin::url_parts(webapp_url);
        if scheme != "https" || netloc.is_empty() {
            return None;
        }
        Some(format!("https://{netloc}{}", CALLBACK_PATH.replace("{key}", key)))
    }

    pub fn is_ready(settings: &Settings, webapp_url: &str, key: &str) -> bool {
        let Some(provider) = Provider::from_key(key) else {
            return false;
        };
        let values = gateway_settings(settings, key);
        if !values.get("enabled").is_some_and(truthy) || callback_url(webapp_url, key).is_none() {
            return false;
        }
        let sandbox = values.get("sandbox").is_some_and(truthy);
        !merchant_for(settings, provider, sandbox).is_empty()
    }

    pub fn mask_merchant(merchant: &str) -> String {
        let merchant = merchant.trim();
        if merchant.is_empty() {
            return String::new();
        }
        let chars: Vec<char> = merchant.chars().collect();
        if chars.len() > 10 {
            let head: String = chars[..4].iter().collect();
            let tail: String = chars[chars.len() - 4..].iter().collect();
            format!("{head}****{tail}")
        } else {
            "****".to_string()
        }
    }

    pub fn updated_settings(settings: &Settings, key: &str, changes: &Map<String, Value>) -> Value {
        let mut all = match settings.get("ir_gateways") {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let mut current = gateway_settings(settings, key);
        for (name, value) in changes {
            if let Some(known) = current.get_mut(name) {
                *known = value.clone();
            }
        }
        all.insert(key.to_string(), Value::Object(current));
        Value::Object(all)
    }

    pub async fn test_connection(
        webapp_url: &str,
        provider: Provider,
        merchant: &str,
        sandbox: bool,
    ) -> (bool, String) {
        let key = provider.key();
        let callback =
            callback_url(webapp_url, key).unwrap_or_else(|| "https://example.com/callback".to_string());
        let result = provider
            .request_payment(
                &provider.merchant_for(merchant.trim(), sandbox),
                sandbox,
                TEST_AMOUNT_RIAL,
                "Connection test",
                &callback,
                &format!("{}-TEST", provider.order_prefix()),
            )
            .await;
        match result {
            Ok(authority) => {
                let mode = if sandbox {
                    fa("admin_ir_gateways.mode_button_test")
                } else {
                    fa("admin_ir_gateways.mode_button_live")
                };
                let short: String = authority.chars().take(16).collect();
                (
                    true,
                    fa_with("ir_gateway.connected", &[("mode", &mode), ("authority", &short)]),
                )
            }
            Err(err) => (false, err.message),
        }
    }
}

pub const MAX_OPEN_PAYMENTS: i64 = 3;
pub const PROVIDERS: [Provider; 2] = [Provider::Zarinpal, Provider::Zibal];

impl Provider {
    pub fn emoji(self) -> &'static str {
        match self {
            Self::Zarinpal => "🟡",
            Self::Zibal => "🔵",
        }
    }

    pub fn order_prefix(self) -> &'static str {
        match self {
            Self::Zarinpal => "ZP",
            Self::Zibal => "ZB",
        }
    }

    pub fn start_pay_url(self, authority: &str, sandbox: bool) -> String {
        match self {
            Self::Zarinpal if sandbox => {
                format!("https://sandbox.zarinpal.com/pg/StartPay/{authority}")
            }
            Self::Zarinpal => format!("https://payment.zarinpal.com/pg/StartPay/{authority}"),
            Self::Zibal => format!("https://gateway.zibal.ir/start/{authority}"),
        }
    }

    fn request_error(self, code: i64) -> String {
        let known = match (self, code) {
            (Self::Zarinpal, -9) => fa("ir_gateway.zarinpal_bad_request"),
            (Self::Zarinpal, -10) => fa("ir_gateway.zarinpal_bad_merchant"),
            (Self::Zarinpal, -11) => fa("ir_gateway.zarinpal_merchant_inactive"),
            (Self::Zarinpal, -12) => fa("ir_gateway.too_many_tries"),
            (Self::Zarinpal, -15) => fa("ir_gateway.zarinpal_suspended"),
            (Self::Zarinpal, -16) => fa("ir_gateway.zarinpal_level_too_low"),
            (Self::Zibal, 102) => fa("ir_gateway.zibal_merchant_not_found"),
            (Self::Zibal, 103) => fa("ir_gateway.zibal_merchant_inactive"),
            (Self::Zibal, 104) => fa("ir_gateway.zibal_merchant_invalid"),
            (Self::Zibal, 105) => fa("ir_gateway.zibal_amount_too_low"),
            (Self::Zibal, 106) => fa("ir_gateway.zibal_bad_callback"),
            (Self::Zibal, 113) => fa("ir_gateway.zibal_amount_too_high"),
            (Self::Zarinpal, _) => return fa_with("ir_gateway.zarinpal_error", &[("code", &code)]),
            (Self::Zibal, _) => return fa_with("ir_gateway.zibal_error", &[("code", &code)]),
        };
        known.to_string()
    }

    pub async fn request_payment(
        self,
        merchant: &str,
        sandbox: bool,
        amount_rial: i64,
        description: &str,
        callback: &str,
        order_id: &str,
    ) -> Result<String, GatewayError> {
        let (code, authority) = match self {
            Self::Zarinpal => {
                let mut body = Map::new();
                body.insert("amount".into(), Value::from(amount_rial));
                body.insert("currency".into(), Value::from("IRR"));
                body.insert("description".into(), Value::from(description));
                body.insert("callback_url".into(), Value::from(callback));
                body.insert("metadata".into(), json!({ "order_id": order_id }));
                let (code, payload) = self
                    .zarinpal_call(merchant, sandbox, "/pg/v4/payment/request.json", body)
                    .await?;
                let authority = payload
                    .get("authority")
                    .filter(|v| truthy(v))
                    .map(py_str)
                    .unwrap_or_default();
                (code, authority)
            }
            Self::Zibal => {
                let mut body = Map::new();
                body.insert("amount".into(), Value::from(amount_rial));
                body.insert("callbackUrl".into(), Value::from(callback));
                body.insert("description".into(), Value::from(description));
                body.insert("orderId".into(), Value::from(order_id));
                let (code, data) = self.zibal_call(merchant, "/v1/request", body).await?;
                let track_id = data
                    .get("trackId")
                    .filter(|v| truthy(v))
                    .map(py_str)
                    .unwrap_or_default();
                (code, track_id)
            }
        };
        if code != 100 || authority.is_empty() {
            return Err(GatewayError {
                message: self.request_error(code),
                code: Some(code),
                unreachable: false,
            });
        }
        Ok(authority)
    }
}

pub fn setting_int(values: &Map<String, Value>, key: &str) -> i64 {
    values
        .get(key)
        .filter(|value| truthy(value))
        .and_then(py_int)
        .unwrap_or(0)
}

pub fn is_enabled(settings: &Settings, key: &str) -> bool {
    gateway_settings(settings, key).get("enabled").is_some_and(truthy)
}

pub fn is_sandbox(settings: &Settings, key: &str) -> bool {
    gateway_settings(settings, key).get("sandbox").is_some_and(truthy)
}

pub fn deposit_limits(settings: &Settings, key: &str) -> (i64, i64) {
    let values = gateway_settings(settings, key);
    (
        setting_int(&values, "deposit_min"),
        setting_int(&values, "deposit_max"),
    )
}

pub fn deposit_bonus_percent(settings: &Settings, key: &str) -> i64 {
    let values = gateway_settings(settings, key);
    if !values.get("bonus_enabled").is_some_and(truthy) {
        return 0;
    }
    setting_int(&values, "bonus_percent")
}

pub fn callback_url(webapp_url: &str, key: &str) -> Option<String> {
    let (scheme, netloc) = super::gateway_admin::url_parts(webapp_url);
    if scheme != "https" || netloc.is_empty() {
        return None;
    }
    Some(format!("https://{netloc}/api/payments/{key}/callback"))
}

pub fn is_ready(ctx: &Ctx, settings: &Settings, key: &str) -> bool {
    let Some(provider) = Provider::from_key(key) else {
        return false;
    };
    if !is_enabled(settings, key) || callback_url(&ctx.app.config.webapp_url, key).is_none() {
        return false;
    }
    !merchant_for(settings, provider, is_sandbox(settings, key)).is_empty()
}

pub fn is_available_for(ctx: &Ctx, settings: &Settings, key: &str, user_id: Option<i64>) -> bool {
    if !is_ready(ctx, settings, key) {
        return false;
    }
    !is_sandbox(settings, key) || user_id.is_some_and(|id| ctx.app.config.admin_ids.contains(&id))
}

pub fn available_gateways(ctx: &Ctx, settings: &Settings, user_id: Option<i64>) -> Vec<Provider> {
    PROVIDERS
        .into_iter()
        .filter(|provider| is_available_for(ctx, settings, provider.key(), user_id))
        .collect()
}

pub fn payment_url(payment: &IrGatewayPayment) -> Option<String> {
    let provider = Provider::from_key(&payment.gateway)?;
    let authority = payment.authority.as_deref().filter(|a| !a.is_empty())?;
    Some(provider.start_pay_url(authority, payment.sandbox))
}

pub async fn create_deposit(
    ctx: &Ctx,
    key: &str,
    user_id: i64,
    amount: i64,
    source: &str,
    log: &str,
) -> anyhow::Result<IrGatewayPayment> {
    let provider =
        Provider::from_key(key).ok_or_else(|| GatewayError::new(fa("ir_gateway.invalid_gateway")))?;
    let db = &ctx.app.db;
    let settings = settings_repo::get_settings(db).await;
    let Some(settings) = settings.filter(|s| is_available_for(ctx, s, key, Some(user_id))) else {
        return Err(
            GatewayError::new(fa_with("ir_gateway.gateway_off", &[("title", &provider.title())])).into(),
        );
    };
    let (min_amount, max_amount) = deposit_limits(&settings, key);
    if amount < min_amount || amount > max_amount {
        return Err(GatewayError::new(fa_with(
            "ir_gateway.amount_range",
            &[
                ("min", &fmt_int_commas(min_amount)),
                ("max", &fmt_int_commas(max_amount)),
            ],
        ))
        .into());
    }
    if ir_gateway_payments::count_open_for_user(db, user_id).await? >= MAX_OPEN_PAYMENTS {
        return Err(GatewayError::new(fa("ir_gateway.too_many_open")).into());
    }
    let Some(callback) = callback_url(&ctx.app.config.webapp_url, key) else {
        return Err(GatewayError::new(fa("ir_gateway.no_callback")).into());
    };
    let sandbox = is_sandbox(&settings, key);
    let payment =
        ir_gateway_payments::create(db, key, provider.order_prefix(), user_id, amount, sandbox, source)
            .await?;
    let requested = provider
        .request_payment(
            &merchant_for(&settings, provider, sandbox),
            sandbox,
            amount * 10,
            &fa_with(
                "ir_gateway.payment_description",
                &[("user_id", &user_id), ("order_id", &payment.order_id)],
            ),
            &callback,
            &payment.order_id,
        )
        .await;
    let authority = match requested {
        Ok(authority) => authority,
        Err(err) => {
            ir_gateway_payments::delete(db, payment.id).await?;
            return Err(err.into());
        }
    };
    let payment = ir_gateway_payments::update(db, payment.id, vec![("authority", authority.as_str().into())])
        .await?
        .unwrap_or(payment);
    let source_key = if source == "webapp" {
        "admin_logs.gateway_from_webapp"
    } else {
        "admin_logs.gateway_from_bot"
    };
    let render = |lang: &str| {
        I18n::global().t(
            "admin_logs.gateway_new_payment",
            Some(lang),
            &[
                ("hashtag", &provider.hashtag()),
                ("test_tag", &test_tag(sandbox, lang)),
                ("source", &I18n::global().t(source_key, Some(lang), &[])),
                ("user_id", &user_id),
                ("order_id", &payment.order_id),
                ("amount", &fmt_int_commas(amount)),
            ],
        )
    };
    let message = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(user_id);
    ctx.enqueue_log_text(log, message).await;
    Ok(payment)
}

#[cfg(test)]
mod tests {
    use futures_util::future::join_all;

    use super::*;
    use crate::tests::{entry, run};

    #[test]
    fn payment_verified_twice_credits_once() {
        run(|w| async move {
            let user = w.user(0).await;
            let payment = ir_gateway_payments::create(w.db(), "zarinpal", "ZP", user, 1000, false, "bot")
                .await
                .unwrap();
            let settings = settings_repo::get_settings(w.db()).await.unwrap();
            let credits = (0..8).map(|_| {
                let result = VerifyResult {
                    outcome: Outcome::Paid,
                    ref_id: Some("ref".into()),
                    card_pan: None,
                    detail: None,
                };
                credit_payment(&w.ctx, &settings, Provider::Zarinpal, payment.clone(), result)
            });
            for paid in join_all(credits).await {
                assert_eq!(paid.unwrap().status, "completed");
            }
            assert_eq!(w.ledger(user).await, [entry(1000, "topup_gateway")]);
        });
    }
}
