use std::time::Duration;

use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_core::send_queue::Button;
use pgb_domain::db::SqlValue;
use pgb_domain::models::{Settings, TonPaysInvoice};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{settings as settings_repo, tonpays_invoices};
use pgb_telegram::ParseMode;
use serde_json::Value;

use super::support::{
    calculate_payment_bonus, http_client, inline_row, log_type, py_int, py_str, send_text, setting,
    setting_f64, truthy,
};
use crate::billing::direct_pay;
use crate::{Ctx, LogText};

pub const BASE_URL: &str = "https://tonpays.online";
pub const MODE_STANDARD: &str = "standard";
pub const MODE_CUSTOM: &str = "custom";
pub const LOCAL_EXPIRY_SECONDS: f64 = 24.0 * 60.0 * 60.0;
pub const POLL_BATCH: i64 = 30;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

pub fn status_label(status: &str) -> String {
    match status {
        "pending" => fa("tonpays_gateway.status_pending"),
        "processing" => fa("tonpays_gateway.status_processing"),
        "completed" => fa("tonpays_gateway.status_completed"),
        "need_action" => fa("tonpays_gateway.status_need_action"),
        "rejected" => fa("tonpays_gateway.status_rejected"),
        "expired" => fa("tonpays_gateway.status_expired"),
        "canceled" => fa("tonpays_gateway.status_canceled"),
        "" => fa("tonpays_gateway.status_unknown"),
        other => other,
    }
    .to_string()
}

fn mode_name(mode: &str, lang: &str) -> String {
    let key = if mode == MODE_CUSTOM {
        "admin_logs.tonpays_mode_custom"
    } else {
        "admin_logs.tonpays_mode_standard"
    };
    I18n::global().t(key, Some(lang), &[])
}

fn error_message(code: &str) -> Option<&'static str> {
    Some(match code {
        "MISSING_API_KEY" => fa("tonpays_gateway.api_key_missing"),
        "INVALID_API_KEY" => fa("tonpays_gateway.api_key_invalid"),
        "INACTIVE_API_KEY" => fa("tonpays_gateway.api_key_inactive"),
        "WRONG_API_KEY_KIND" => fa("tonpays_gateway.wrong_api_key_kind"),
        "ACCOUNT_NOT_VERIFIED" => fa("tonpays_gateway.account_not_verified"),
        "ACCOUNT_SUSPENDED" => fa("tonpays_gateway.account_suspended"),
        "STORE_INACTIVE" => fa("tonpays_gateway.store_inactive"),
        "GATEWAY_NOT_APPROVED" => fa("tonpays_gateway.gateway_not_approved"),
        "DUPLICATE_ORDER_ID" => fa("tonpays_gateway.duplicate_order"),
        "AMOUNT_TOO_LOW" => fa("tonpays_gateway.amount_too_low"),
        "AMOUNT_TOO_HIGH" => fa("tonpays_gateway.amount_too_high"),
        "INVALID_BUYER_CHAT_ID" => fa("tonpays_gateway.invalid_buyer"),
        "INVALID_CALLBACK_URL" => fa("tonpays_gateway.invalid_callback"),
        "INVALID_RECEIPT_TYPE" => fa("tonpays_gateway.receipt_not_image"),
        "RECEIPT_TOO_LARGE" => fa("tonpays_gateway.receipt_too_large"),
        "RATE_LIMIT_EXCEEDED" => fa("tonpays_gateway.rate_limited"),
        "INVOICE_NOT_FOUND" => fa("tonpays_gateway.invoice_not_found"),
        "ACCESS_DENIED" => fa("tonpays_gateway.access_denied"),
        _ => return None,
    })
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct TonPaysError {
    pub message: String,
    pub code: Option<String>,
    pub status: Option<u16>,
}

pub fn api_key_for(settings: &Settings, mode: &str) -> String {
    let key = if mode == MODE_CUSTOM {
        "tonpays_custom_key"
    } else {
        "tonpays_api_key"
    };
    let value = setting(settings, key);
    if truthy(&value) {
        py_str(&value).trim().to_string()
    } else {
        String::new()
    }
}

fn parse_error(data: &Value) -> (Option<String>, Option<String>) {
    for field in ["error", "detail"] {
        match data.get(field) {
            Some(Value::Object(map)) => {
                let text = |key: &str| map.get(key).filter(|v| !v.is_null()).map(py_str);
                return (text("code"), text("message"));
            }
            Some(Value::String(text)) => return (None, Some(text.clone())),
            Some(Value::Array(items)) if !items.is_empty() => {
                let first = &items[0];
                let message = match first {
                    Value::Object(map) => map.get("msg").filter(|v| !v.is_null()).map(py_str),
                    other => Some(py_str(other)),
                };
                return (None, message);
            }
            _ => {}
        }
    }
    match data.get("message") {
        Some(Value::String(text)) => (None, Some(text.clone())),
        _ => (None, None),
    }
}

pub struct TonPaysClient {
    api_key: String,
    mode: String,
    http: reqwest::Client,
}

impl TonPaysClient {
    pub fn new(api_key: String, mode: &str) -> Self {
        Self {
            api_key,
            mode: mode.to_string(),
            http: http_client(HTTP_TIMEOUT),
        }
    }

    async fn request(&self, method: reqwest::Method, path: &str) -> Result<Value, TonPaysError> {
        self.request_with(method, path, |builder| builder).await
    }

    async fn request_with(
        &self,
        method: reqwest::Method,
        path: &str,
        body: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<Value, TonPaysError> {
        if self.api_key.is_empty() {
            return Err(TonPaysError {
                message: error_message("MISSING_API_KEY").unwrap_or_default().into(),
                code: Some("MISSING_API_KEY".into()),
                status: None,
            });
        }
        let sent = body(
            self.http
                .request(method.clone(), format!("{BASE_URL}{path}"))
                .header("X-API-Key", &self.api_key),
        )
        .send()
        .await;
        let unreachable = |err: reqwest::Error| {
            tracing::error!("TonPays request {method} {path} failed: {err}");
            TonPaysError {
                message: fa("tonpays_gateway.unreachable").into(),
                code: None,
                status: None,
            }
        };
        let response = sent.map_err(unreachable)?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(unreachable)?;
        let data = match serde_json::from_slice::<Value>(&body) {
            Ok(Value::Object(map)) => Value::Object(map),
            _ => Value::Object(Default::default()),
        };
        if status >= 400 || data.get("success") == Some(&Value::Bool(false)) {
            let (mut code, text) = parse_error(&data);
            if code.is_none() && status == 404 {
                code = Some("INVOICE_NOT_FOUND".into());
            }
            let body_text = String::from_utf8_lossy(&body);
            let snippet: String = body_text.chars().take(500).collect();
            tracing::warn!(
                "TonPays {method} {path} -> {status} {} {} | body={snippet}",
                code.as_deref().unwrap_or("None"),
                text.as_deref().unwrap_or("None")
            );
            let fallback = fa_with(
                "tonpays_gateway.http_error",
                &[
                    ("status", &status),
                    (
                        "detail",
                        &text
                            .as_deref()
                            .filter(|t| !t.is_empty())
                            .map(|t| format!(": {t}"))
                            .unwrap_or_default(),
                    ),
                ],
            );
            let message = code
                .as_deref()
                .and_then(error_message)
                .map_or(fallback, str::to_string);
            return Err(TonPaysError {
                message,
                code,
                status: Some(status),
            });
        }
        match data.get("data") {
            Some(Value::Object(payload)) if data.get("invoice_id").is_none() => {
                Ok(Value::Object(payload.clone()))
            }
            _ => Ok(data),
        }
    }

    pub async fn check(&self, invoice_id: &str) -> Result<Value, TonPaysError> {
        let prefix = if self.mode == MODE_CUSTOM {
            "/api/custom/v1"
        } else {
            "/api/v1"
        };
        self.request(
            reqwest::Method::GET,
            &format!("{prefix}/invoices/check/{invoice_id}"),
        )
        .await
    }
}

fn is_open(status: &str) -> bool {
    tonpays_invoices::OPEN_STATUSES.contains(&status)
}

fn age_seconds(invoice: &TonPaysInvoice) -> f64 {
    pgb_core::time::now_f64() - invoice.created_at as f64
}

async fn notify_user(ctx: &Ctx, invoice: &TonPaysInvoice, text: &str, rows: Option<Vec<Vec<Button>>>) {
    if let Err(err) = send_text(ctx, invoice.user_id, text, ParseMode::Html, rows).await {
        tracing::warn!("TonPays user notify failed for {}: {err}", invoice.user_id);
    }
}

async fn bump(ctx: &Ctx, invoice: &TonPaysInvoice) -> anyhow::Result<()> {
    tonpays_invoices::update(&ctx.app.db, invoice.id, Vec::new()).await?;
    Ok(())
}

pub async fn refresh_invoice(ctx: &Ctx, invoice: TonPaysInvoice) -> anyhow::Result<TonPaysInvoice> {
    let Some(invoice_id) = invoice.invoice_id.clone().filter(|id| !id.is_empty()) else {
        return Ok(invoice);
    };
    if !is_open(&invoice.status) {
        return Ok(invoice);
    }
    let db = &ctx.app.db;
    let settings = settings_repo::get_settings(db)
        .await
        .ok_or_else(|| anyhow::anyhow!("settings row is missing"))?;
    let client = TonPaysClient::new(api_key_for(&settings, &invoice.mode), &invoice.mode);
    let data = match client.check(&invoice_id).await {
        Ok(data) => data,
        Err(err) => {
            tracing::warn!("TonPays check failed for {invoice_id}: {}", err.message);
            if age_seconds(&invoice) > LOCAL_EXPIRY_SECONDS {
                return close_invoice(ctx, invoice, "expired").await;
            }
            bump(ctx, &invoice).await?;
            return Ok(invoice);
        }
    };

    let status = match data.get("status") {
        Some(value) if truthy(value) => py_str(value),
        _ => invoice.status.clone(),
    };
    let mut invoice = invoice;
    if let Some(final_amount) = data.get("final_amount").filter(|v| truthy(v)) {
        let final_amount = py_int(final_amount).ok_or_else(|| anyhow::anyhow!("invalid final_amount"))?;
        if let Some(updated) = tonpays_invoices::update(
            db,
            invoice.id,
            vec![("final_amount", SqlValue::from(final_amount))],
        )
        .await?
        {
            invoice = updated;
        }
    }
    if status == "completed" && data.get("paid") == Some(&Value::Bool(true)) {
        return credit_invoice(ctx, &settings, invoice).await;
    }
    if !is_open(&status) {
        return close_invoice(ctx, invoice, &status).await;
    }
    if age_seconds(&invoice) > LOCAL_EXPIRY_SECONDS {
        return close_invoice(ctx, invoice, "expired").await;
    }
    if status != invoice.status {
        let previous = invoice.status.clone();
        let Some(updated) = tonpays_invoices::update_if_open(
            db,
            invoice.id,
            vec![("status", SqlValue::from(status.as_str()))],
        )
        .await?
        else {
            // Another path closed or credited it meanwhile; never reopen a final invoice.
            return Ok(tonpays_invoices::get(db, invoice.id).await?.unwrap_or(invoice));
        };
        invoice = updated;
        if status == "need_action" && previous != "need_action" {
            let text = fa_with(
                "tonpays_gateway.needs_action",
                &[("invoice_id", &invoice.invoice_id.as_deref().unwrap_or("None"))],
            );
            notify_user(ctx, &invoice, &text, None).await;
        }
    } else {
        bump(ctx, &invoice).await?;
    }
    Ok(invoice)
}

async fn credit_invoice(
    ctx: &Ctx,
    settings: &Settings,
    invoice: TonPaysInvoice,
) -> anyhow::Result<TonPaysInvoice> {
    let db = &ctx.app.db;
    let bonus = calculate_payment_bonus(
        invoice.amount,
        settings.flag("tonpays_bonus_enabled"),
        setting_f64(settings, "tonpays_bonus_percent"),
    );
    let total_amount = invoice.amount + bonus;
    let Some((invoice, new_balance)) =
        tonpays_invoices::approve_and_credit(db, invoice.id, total_amount).await
    else {
        return Ok(tonpays_invoices::get(db, invoice.id).await?.unwrap_or(invoice));
    };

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
            &[
                ("bonus", &fmt_int_commas(bonus)),
                ("percent", &py_str(&setting(settings, "tonpays_bonus_percent"))),
            ],
        )
    };
    let invoice_id = invoice.invoice_id.as_deref().unwrap_or("None");
    let followups = async {
        if !direct_pay::try_fulfill_after_crypto_credit(ctx, invoice.id, invoice.user_id).await? {
            let user_message = fa_with(
                "tonpays_gateway.paid",
                &[
                    ("invoice_id", &invoice_id),
                    ("amount", &fmt_int_commas(invoice.amount)),
                    ("bonus", &bonus_line(DEFAULT_LANGUAGE)),
                    ("balance", &fmt_int_commas(new_balance)),
                    ("order_id", &invoice.order_id),
                ],
            );
            notify_user(ctx, &invoice, &user_message, Some(balance_btn.clone())).await;
        }
        let render = |lang: &str| {
            I18n::global().t(
                "admin_logs.tonpays_paid",
                Some(lang),
                &[
                    ("user_id", &invoice.user_id),
                    ("invoice_id", &invoice_id),
                    ("order_id", &invoice.order_id),
                    ("amount", &fmt_int_commas(invoice.amount)),
                    ("final_amount", &fmt_int_commas(invoice.final_amount.unwrap_or(0))),
                    ("bonus", &bonus_line(lang)),
                    ("balance", &fmt_int_commas(new_balance)),
                    ("mode", &mode_name(&invoice.mode, lang)),
                ],
            )
        };
        let log = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(invoice.user_id);
        ctx.enqueue_log_with_buttons(log_type::CRYPTO, log, balance_btn.clone())
            .await;
        anyhow::Ok(())
    };
    if let Err(err) = followups.await {
        tracing::error!(
            "TonPays post-credit notification failed for {}: {err:#}",
            invoice.order_id
        );
    }
    Ok(invoice)
}

async fn close_invoice(ctx: &Ctx, invoice: TonPaysInvoice, status: &str) -> anyhow::Result<TonPaysInvoice> {
    let db = &ctx.app.db;
    let Some(invoice) =
        tonpays_invoices::update_if_open(db, invoice.id, vec![("status", SqlValue::from(status))]).await?
    else {
        // Already final (e.g. credited a moment ago): keep that state, notify nobody.
        return Ok(tonpays_invoices::get(db, invoice.id).await?.unwrap_or(invoice));
    };
    direct_pay::cancel_after_crypto_expire(ctx, invoice.id, invoice.user_id).await;
    let label = status_label(status);
    let invoice_id = invoice.invoice_id.as_deref().unwrap_or("None");
    let text = fa_with(
        "tonpays_gateway.closed",
        &[
            ("invoice_id", &invoice_id),
            ("label", &label),
            ("amount", &fmt_int_commas(invoice.amount)),
        ],
    );
    notify_user(ctx, &invoice, &text, Some(inline_row(format!("🚫 {label}")))).await;
    let render = |lang: &str, status: &str| {
        I18n::global().t(
            "admin_logs.tonpays_closed",
            Some(lang),
            &[
                ("user_id", &invoice.user_id),
                ("invoice_id", &invoice_id),
                ("amount", &fmt_int_commas(invoice.amount)),
                ("status", &status),
            ],
        )
    };
    let log = LogText::new(render(DEFAULT_LANGUAGE, &label), render("en", status)).about(invoice.user_id);
    ctx.enqueue_log_text(log_type::CRYPTO, log).await;
    Ok(invoice)
}

pub async fn check_payments(ctx: &Ctx) -> anyhow::Result<()> {
    for invoice in tonpays_invoices::list_open(&ctx.app.db, POLL_BATCH).await? {
        let order_id = invoice.order_id.clone();
        if let Err(err) = refresh_invoice(ctx, invoice).await {
            tracing::error!("TonPays refresh failed for {order_id}: {err:#}");
        }
    }
    Ok(())
}

pub const MAX_OPEN_INVOICES: i64 = 3;
pub const RECEIPT_MAX_BYTES: usize = 10 * 1024 * 1024;

fn flow_error(message: impl Into<String>) -> TonPaysError {
    TonPaysError {
        message: message.into(),
        code: None,
        status: None,
    }
}

pub fn gateway_mode(settings: &Settings) -> &'static str {
    let value = setting(settings, "tonpays_mode");
    let mode = if truthy(&value) {
        py_str(&value)
    } else {
        MODE_STANDARD.to_string()
    };
    if mode == MODE_CUSTOM {
        MODE_CUSTOM
    } else {
        MODE_STANDARD
    }
}

pub fn is_ready(settings: &Settings) -> bool {
    settings.flag("tonpays_enabled") && !api_key_for(settings, gateway_mode(settings)).is_empty()
}

pub fn deposit_limits(settings: &Settings) -> (i64, i64) {
    (
        settings.get_i64("tonpays_deposit_min").unwrap_or(0),
        settings.get_i64("tonpays_deposit_max").unwrap_or(0),
    )
}

fn optional_text(data: &Value, key: &str) -> Option<String> {
    data.get(key).filter(|value| !value.is_null()).map(py_str)
}

fn multipart_body(filename: &str, content: &[u8], content_type: &str) -> (String, Vec<u8>) {
    let boundary: String = {
        use rand::Rng;
        let mut rng = rand::rng();
        (0..32)
            .map(|_| char::from(b"0123456789abcdef"[rng.random_range(0..16)]))
            .collect()
    };
    let escaped = filename.replace('"', "%22");
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{escaped}\"\r\nContent-Type: {content_type}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

impl TonPaysClient {
    pub async fn create_invoice(
        &self,
        amount: i64,
        order_id: &str,
        buyer_chat_id: i64,
        callback_url: Option<&str>,
    ) -> Result<Value, TonPaysError> {
        let mut body = serde_json::Map::new();
        body.insert("amount".into(), Value::from(amount));
        body.insert("order_id".into(), Value::from(order_id));
        body.insert("buyer_chat_id".into(), Value::from(buyer_chat_id));
        if let Some(url) = callback_url {
            body.insert("callback_url".into(), Value::from(url));
        }
        let path = if self.mode == MODE_CUSTOM {
            "/api/custom/v1/invoices/telegram/create"
        } else {
            "/api/v1/invoices/create"
        };
        let send = |body: serde_json::Map<String, Value>| {
            self.request_with(reqwest::Method::POST, path, move |builder| {
                builder.json(&Value::Object(body))
            })
        };
        match send(body.clone()).await {
            Ok(data) => Ok(data),
            Err(err) => {
                // Optional fields TonPays may reject: drop the rejected one and retry once.
                let field = match err.code.as_deref() {
                    Some("INVALID_CALLBACK_URL") => Some("callback_url"),
                    Some("INVALID_BUYER_CHAT_ID") if self.mode == MODE_STANDARD => Some("buyer_chat_id"),
                    _ => None,
                };
                let Some(field) = field.filter(|field| body.contains_key(*field)) else {
                    return Err(err);
                };
                tracing::warn!(
                    "TonPays rejected {field} ({}); retrying without it",
                    err.code.as_deref().unwrap_or("None")
                );
                body.remove(field);
                send(body).await
            }
        }
    }

    pub async fn change_card(&self, invoice_id: &str) -> Result<Value, TonPaysError> {
        self.request(
            reqwest::Method::POST,
            &format!("/api/custom/v1/invoices/{invoice_id}/change-card"),
        )
        .await
    }

    pub async fn upload_receipt(
        &self,
        invoice_id: &str,
        content: &[u8],
        filename: &str,
        content_type: &str,
    ) -> Result<Value, TonPaysError> {
        let filename = if filename.is_empty() {
            "receipt.jpg"
        } else {
            filename
        };
        let content_type = if content_type.is_empty() {
            "image/jpeg"
        } else {
            content_type
        };
        let (header, body) = multipart_body(filename, content, content_type);
        self.request_with(
            reqwest::Method::POST,
            &format!("/api/custom/v1/invoices/{invoice_id}/receipt"),
            move |builder| builder.header("Content-Type", header).body(body),
        )
        .await
    }
}

async fn client_for(ctx: &Ctx, invoice: &TonPaysInvoice) -> anyhow::Result<TonPaysClient> {
    let settings = settings_repo::get_settings(&ctx.app.db)
        .await
        .ok_or_else(|| anyhow::anyhow!("settings row is missing"))?;
    Ok(TonPaysClient::new(
        api_key_for(&settings, &invoice.mode),
        &invoice.mode,
    ))
}

pub async fn create_deposit(
    ctx: &Ctx,
    user_id: i64,
    amount: i64,
    source: &str,
    log: &str,
) -> anyhow::Result<TonPaysInvoice> {
    let db = &ctx.app.db;
    let settings = settings_repo::get_settings(db).await;
    let Some(settings) = settings.filter(|s| is_ready(s)) else {
        return Err(flow_error(fa("tonpays_gateway.gateway_off")).into());
    };
    let (min_amount, max_amount) = deposit_limits(&settings);
    if amount < min_amount || amount > max_amount {
        return Err(flow_error(fa_with(
            "ir_gateway.amount_range",
            &[
                ("min", &fmt_int_commas(min_amount)),
                ("max", &fmt_int_commas(max_amount)),
            ],
        ))
        .into());
    }
    if tonpays_invoices::count_open_for_user(db, user_id).await? >= MAX_OPEN_INVOICES {
        return Err(flow_error(fa("tonpays_gateway.too_many_open")).into());
    }
    let mode = gateway_mode(&settings);
    let invoice = tonpays_invoices::create(db, user_id, amount, mode, source).await?;
    let callback = super::gateway_admin::tonpays_callback_url(&ctx.app.config.webapp_url);
    let created = TonPaysClient::new(api_key_for(&settings, mode), mode)
        .create_invoice(amount, &invoice.order_id, user_id, callback.as_deref())
        .await;
    let data = match created {
        Ok(data) => data,
        Err(err) => {
            tonpays_invoices::delete(db, invoice.id).await?;
            return Err(err.into());
        }
    };
    let final_amount = match data.get("final_amount") {
        Some(value) if truthy(value) => {
            py_int(value).ok_or_else(|| anyhow::anyhow!("invalid final_amount"))?
        }
        _ => amount,
    };
    let status = match data.get("status") {
        Some(value) if truthy(value) => py_str(value),
        _ => "pending".to_string(),
    };
    let invoice = tonpays_invoices::update(
        db,
        invoice.id,
        vec![
            ("invoice_id", optional_text(&data, "invoice_id").into()),
            ("final_amount", final_amount.into()),
            ("status", status.into()),
            ("invoice_url", optional_text(&data, "invoice_url").into()),
            ("web_invoice_url", optional_text(&data, "web_invoice_url").into()),
            ("card_number", optional_text(&data, "card_number").into()),
            ("card_name", optional_text(&data, "card_name").into()),
        ],
    )
    .await?
    .ok_or_else(|| anyhow::anyhow!("TonPays invoice vanished after create"))?;
    let source_key = if source == "webapp" {
        "admin_logs.gateway_from_webapp"
    } else {
        "admin_logs.gateway_from_bot"
    };
    let render = |lang: &str| {
        I18n::global().t(
            "admin_logs.tonpays_new_invoice",
            Some(lang),
            &[
                ("source", &I18n::global().t(source_key, Some(lang), &[])),
                ("user_id", &user_id),
                ("invoice_id", &invoice.invoice_id.as_deref().unwrap_or("None")),
                ("amount", &fmt_int_commas(amount)),
                ("final_amount", &fmt_int_commas(invoice.final_amount.unwrap_or(0))),
                ("mode", &mode_name(mode, lang)),
            ],
        )
    };
    let message = LogText::new(render(DEFAULT_LANGUAGE), render("en")).about(user_id);
    ctx.enqueue_log_text(log, message).await;
    Ok(invoice)
}

fn custom_actionable(invoice: &TonPaysInvoice) -> bool {
    invoice.mode == MODE_CUSTOM
        && is_open(&invoice.status)
        && invoice.invoice_id.as_deref().is_some_and(|id| !id.is_empty())
}

pub async fn change_card(ctx: &Ctx, invoice: &TonPaysInvoice) -> anyhow::Result<Value> {
    if !custom_actionable(invoice) {
        return Err(flow_error(fa("tonpays_gateway.change_card_refused")).into());
    }
    let invoice_id = invoice.invoice_id.clone().unwrap_or_default();
    let data = client_for(ctx, invoice).await?.change_card(&invoice_id).await?;
    let pick = |key: &str, current: &Option<String>| match data.get(key) {
        Some(value) if truthy(value) => Some(py_str(value)),
        _ => current.clone(),
    };
    let final_amount = match data.get("final_amount") {
        Some(value) if truthy(value) => {
            py_int(value).ok_or_else(|| anyhow::anyhow!("invalid final_amount"))?
        }
        _ => invoice
            .final_amount
            .filter(|amount| *amount != 0)
            .unwrap_or(invoice.amount),
    };
    tonpays_invoices::update(
        &ctx.app.db,
        invoice.id,
        vec![
            ("card_number", pick("card_number", &invoice.card_number).into()),
            ("card_name", pick("card_name", &invoice.card_name).into()),
            ("final_amount", final_amount.into()),
        ],
    )
    .await?;
    Ok(data)
}

pub async fn submit_receipt(
    ctx: &Ctx,
    invoice: TonPaysInvoice,
    content: &[u8],
    filename: &str,
    content_type: &str,
) -> anyhow::Result<TonPaysInvoice> {
    if !custom_actionable(&invoice) {
        return Err(flow_error(fa("tonpays_gateway.receipt_refused")).into());
    }
    if content.is_empty() || content.len() > RECEIPT_MAX_BYTES {
        return Err(flow_error(error_message("RECEIPT_TOO_LARGE").unwrap_or_default()).into());
    }
    let invoice_id = invoice.invoice_id.clone().unwrap_or_default();
    let data = client_for(ctx, &invoice)
        .await?
        .upload_receipt(&invoice_id, content, filename, content_type)
        .await?;
    let status = match data.get("status") {
        Some(value) if truthy(value) => py_str(value),
        _ => "processing".to_string(),
    };
    let db = &ctx.app.db;
    let updated = tonpays_invoices::update_if_open(
        db,
        invoice.id,
        vec![("receipt_sent", true.into()), ("status", status.into())],
    )
    .await?;
    match updated {
        Some(updated) => Ok(updated),
        None => Ok(tonpays_invoices::get(db, invoice.id).await?.unwrap_or(invoice)),
    }
}

#[cfg(test)]
mod tests {
    use futures_util::future::join_all;
    use serde_json::json;

    use super::*;
    use crate::tests::{entry, run};

    #[test]
    fn invoice_paid_twice_credits_and_fulfils_once() {
        run(|w| async move {
            let user = w.user(0).await;
            let plan = w.plan(1000, 10, 30).await;
            let payload = json!({"gig": 10, "panel": 1, "selected_plan_id": plan, "username": "tonpays"});
            direct_pay::save_pending(&w.ctx, user, direct_pay::KIND_VPN, 1000, 1000, payload)
                .await
                .unwrap();
            let invoice = tonpays_invoices::create(w.db(), user, 1000, MODE_STANDARD, "bot")
                .await
                .unwrap();
            direct_pay::link_crypto_order(&w.ctx, user, invoice.id)
                .await
                .unwrap()
                .unwrap();
            let settings = settings_repo::get_settings(w.db()).await.unwrap();
            let credits = (0..8).map(|_| credit_invoice(&w.ctx, &settings, invoice.clone()));
            for paid in join_all(credits).await {
                assert_eq!(paid.unwrap().status, "completed");
            }
            assert_eq!(
                w.ledger(user).await,
                [entry(1000, "topup_tonpays"), entry(-1000, "purchase")]
            );
            assert_eq!(w.services(user).await.len(), 1);
        });
    }
}
